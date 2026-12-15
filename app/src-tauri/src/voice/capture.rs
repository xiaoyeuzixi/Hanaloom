use super::{CANCEL, LISTEN, engine::Recognizer, pack};
use cpal::{
    Device, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use hanaloom_core::{AppError, maintenance::DictationEvent};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use tauri::ipc::Channel;

pub(super) fn unavailable() -> AppError {
    AppError::new(
        "voice_device",
        "无法使用麦克风，请检查 Windows 默认输入设备和麦克风权限。",
    )
}

fn mono<T: Sample>(data: &[T], channels: usize) -> Vec<f32>
where
    f32: FromSample<T>,
{
    data.chunks_exact(channels)
        .map(|frame| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32)
        .collect()
}

fn input<T: SizedSample>(
    device: &Device,
    config: StreamConfig,
    tx: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<Stream, AppError>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let overflow = failed.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                // 实时音频线程不等待推理，也不缓存整段录音。
                if !data.is_empty() && tx.try_send(mono(data, channels)).is_err() {
                    overflow.store(true, Ordering::Release);
                }
            },
            move |error| {
                if !matches!(
                    error.kind(),
                    ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun
                ) {
                    failed.store(true, Ordering::Release);
                }
            },
            None,
        )
        .map_err(|_| unavailable())
}

fn level(samples: &[f32]) -> f32 {
    let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
    (power.sqrt() * 9.0).clamp(0., 1.)
}

pub(super) fn listen(
    root: &Path,
    control: &AtomicU8,
    events: &Channel<DictationEvent>,
) -> Result<String, AppError> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(unavailable)?;
    let supported = device.default_input_config().map_err(|_| unavailable())?;
    let config = supported.config();
    let rate = config.sample_rate as i32;
    if config.channels == 0 || !(8000..=384000).contains(&rate) {
        return Err(unavailable());
    }
    let mut recognizer = Recognizer::open(&root.join(pack::INSTALLED))?;
    if control.load(Ordering::Acquire) != LISTEN {
        return Ok(String::new());
    }
    let (tx, rx) = mpsc::sync_channel(128);
    let failed = Arc::new(AtomicBool::new(false));
    let stream = match supported.sample_format() {
        SampleFormat::F32 => input::<f32>(&device, config, tx, failed.clone()),
        SampleFormat::I16 => input::<i16>(&device, config, tx, failed.clone()),
        SampleFormat::I32 => input::<i32>(&device, config, tx, failed.clone()),
        SampleFormat::U16 => input::<u16>(&device, config, tx, failed.clone()),
        _ => Err(unavailable()),
    }?;
    if control.load(Ordering::Acquire) != LISTEN {
        return Ok(String::new());
    }
    stream.play().map_err(|_| unavailable())?;
    let publish = |level, text| {
        events
            .send(DictationEvent::Listening { level, text })
            .map_err(|_| unavailable())
    };
    publish(0.0, None)?;
    let mut last_audio = Instant::now();
    let mut last_event = last_audio;
    let mut peak = 0.0_f32;
    while control.load(Ordering::Acquire) == LISTEN {
        if failed.load(Ordering::Acquire) || last_audio.elapsed() > Duration::from_secs(5) {
            return Err(unavailable());
        }
        let data = match rx.recv_timeout(Duration::from_millis(35)) {
            Ok(data) => data,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Err(unavailable()),
        };
        last_audio = Instant::now();
        peak = peak.max(level(&data));
        let preview = recognizer.feed(rate, &data)?;
        if preview.is_some() || last_event.elapsed() >= Duration::from_millis(80) {
            publish(peak, preview.map(str::to_owned))?;
            peak = 0.;
            last_event = Instant::now();
        }
    }
    // 先关麦，再处理停止前已入队的尾音。取消时直接丢弃。
    drop(stream);
    for data in rx.try_iter() {
        if control.load(Ordering::Acquire) == CANCEL {
            return Ok(String::new());
        }
        recognizer.feed(rate, &data)?;
    }
    if control.load(Ordering::Acquire) == CANCEL {
        return Ok(String::new());
    }
    recognizer.complete(rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_stereo_and_normalizes_levels() {
        assert_eq!(mono(&[0.5f32, -0.5, 1., 0.], 2), [0., 0.5]);
        assert_eq!(mono(&[0i16, i16::MIN], 1), [0., -1.]);
        assert_eq!(mono(&[32768u16], 1), [0.]);
        assert_eq!(level(&[0.; 32]), 0.);
        assert_eq!(level(&[-1., 1.]), 1.);
        assert!(level(&[0.05]) > level(&[0.01]));
    }
}
