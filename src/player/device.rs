//! Opening the default audio device.
//!
//! `rodio::DeviceSinkBuilder::open_default_sink` forces a fixed ~50 ms buffer (2048 frames at
//! 48 kHz) without checking what the device accepts. Some devices reject that: Bluetooth `AirPods`
//! only take 15..=960 frames, so the stream fails to open. Here the same target is
//! clamped into the range the device reports.

use rodio::cpal::traits::HostTrait;
use rodio::cpal::{self, BufferSize, SupportedBufferSize};
use rodio::{DeviceSinkBuilder, DeviceSinkError, DeviceTrait, MixerDeviceSink};

/// Buffer length to aim for, matching rodio's own default.
const TARGET_MS: u32 = 50;

/// Opens the default output device with a buffer size it supports.
///
/// Falls back to rodio's own search (other configs and devices) if that fails, and returns the
/// first error if nothing opens.
pub(crate) fn open_default_sink() -> Result<MixerDeviceSink, DeviceSinkError> {
    open_default_device().or_else(|err| {
        tracing::warn!(error = %err, "default audio device failed, trying others");
        DeviceSinkBuilder::open_default_sink().map_err(|_| err)
    })
}

fn open_default_device() -> Result<MixerDeviceSink, DeviceSinkError> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or(DeviceSinkError::NoDevice)?;
    let config = device
        .default_output_config()
        .map_err(DeviceSinkError::DefaultSinkConfigError)?;
    let buffer = fit_buffer_size(config.sample_rate(), config.buffer_size());
    let name = device
        .description()
        .map_or_else(|_| "unknown".to_owned(), |d| d.name().to_owned());
    tracing::info!(
        device = %name,
        sample_rate = config.sample_rate(),
        supported = ?config.buffer_size(),
        ?buffer,
        "opening audio output"
    );
    DeviceSinkBuilder::from_device(device)?
        .with_buffer_size(buffer)
        .open_stream()
}

/// About [`TARGET_MS`] of audio, kept inside what the device supports.
fn fit_buffer_size(sample_rate: u32, supported: &SupportedBufferSize) -> BufferSize {
    let target = (sample_rate * TARGET_MS / 1000).max(1);
    match *supported {
        SupportedBufferSize::Range { min, max } if min <= max => {
            BufferSize::Fixed(target.clamp(min, max))
        }
        // Nothing to check against: let the OS pick.
        _ => BufferSize::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_to_device_maximum() {
        // AirPods Pro over Bluetooth.
        let range = SupportedBufferSize::Range { min: 15, max: 960 };
        assert_eq!(fit_buffer_size(48_000, &range), BufferSize::Fixed(960));
    }

    #[test]
    fn keeps_target_when_in_range() {
        let range = SupportedBufferSize::Range { min: 14, max: 4096 };
        assert_eq!(fit_buffer_size(48_000, &range), BufferSize::Fixed(2400));
        assert_eq!(fit_buffer_size(44_100, &range), BufferSize::Fixed(2205));
    }

    #[test]
    fn raises_to_device_minimum() {
        let range = SupportedBufferSize::Range {
            min: 4096,
            max: 8192,
        };
        assert_eq!(fit_buffer_size(48_000, &range), BufferSize::Fixed(4096));
    }

    #[test]
    fn unknown_or_bogus_range_uses_os_default() {
        assert_eq!(
            fit_buffer_size(48_000, &SupportedBufferSize::Unknown),
            BufferSize::Default
        );
        let inverted = SupportedBufferSize::Range { min: 10, max: 5 };
        assert_eq!(fit_buffer_size(48_000, &inverted), BufferSize::Default);
    }
}
