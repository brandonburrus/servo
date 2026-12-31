//! macOS records through Core Audio.

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{ErrorKind, FromSample, Sample as _, SampleFormat, SizedSample};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use super::{Deaf, Line, Open};

pub(super) fn open() -> Result<Open, Deaf> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or(Deaf::NoMicrophone)?;
    let supported = device.default_input_config().map_err(failed)?;
    let config = supported.config();
    let (say, samples) = unbounded_channel();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => listen::<f32>(&device, &config, say),
        SampleFormat::I16 => listen::<i16>(&device, &config, say),
        SampleFormat::I32 => listen::<i32>(&device, &config, say),
        other => {
            return Err(Deaf::Failed(format!(
                "the microphone records {other}, which voice input cannot read"
            )));
        }
    }?;
    stream.play().map_err(failed)?;
    Ok(Open {
        rate: config.sample_rate,
        samples,
        on: Box::new(stream),
    })
}

fn listen<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    say: UnboundedSender<Vec<i16>>,
) -> Result<cpal::Stream, Deaf>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let line = Line::new(say);
    let lost = line.clone();
    device
        .build_input_stream(
            config.clone(),
            move |heard: &[T], _: &cpal::InputCallbackInfo| {
                let mono = heard
                    .chunks_exact(channels)
                    .map(|frame| {
                        let sum: f32 = frame.iter().map(|&one| f32::from_sample(one)).sum();
                        i16::from_sample(sum / channels as f32)
                    })
                    .collect();
                line.send(mono);
            },
            move |error| {
                // After these the stream hears nothing more. The others it gets over.
                if matches!(
                    error.kind(),
                    ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
                ) {
                    lost.cut();
                }
            },
            None,
        )
        .map_err(failed)
}

fn failed(error: impl std::fmt::Display) -> Deaf {
    Deaf::Failed(error.to_string())
}
