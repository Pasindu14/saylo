//! Optional rolling checkpoint. The delivery thread only queues PCM blocks.
use super::*;
use std::io::{BufWriter, Write};
use std::sync::mpsc::{sync_channel, SyncSender};

static STATS: Mutex<(f32, f32, f32)> = Mutex::new((0., 0., 0.));
pub fn levels() -> (f32, f32, f32) {
    *STATS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub struct Monitor {
    writer: Option<SyncSender<Vec<i16>>>,
    peak: f32,
    floor: f32,
    frames: usize,
    clipped: usize,
    count: usize,
}
impl Monitor {
    pub fn start(app: &AppHandle, binding: &str) -> Self {
        let mut monitor = Self {
            floor: 1.,
            ..Self::default()
        };
        if private() || !binding.starts_with("transcribe") || !config(app).recovery {
            return monitor;
        }
        let Ok(dir) = directory(app) else {
            return monitor;
        };
        let path = dir.join(format!(
            "take-{}-{}.pcm",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        let (tx, rx) = sync_channel::<Vec<i16>>(128);
        if std::thread::Builder::new()
            .name("checkpoint".into())
            .spawn(move || {
                let Ok(file) = fs::File::create_new(&path) else {
                    log::warn!("Could not create checkpoint");
                    return;
                };
                let mut out = BufWriter::new(file);
                for frame in rx {
                    for sample in frame {
                        if out.write_all(&sample.to_le_bytes()).is_err() {
                            log::warn!("Checkpoint write failed");
                            break;
                        }
                    }
                }
                drop(out);
                if let Err(err) = fs::remove_file(path) {
                    log::warn!("Checkpoint cleanup: {err}")
                }
            })
            .is_ok()
        {
            monitor.writer = Some(tx)
        }
        monitor
    }
    pub fn push(&mut self, frame: &[f32]) {
        if frame.is_empty() {
            return;
        }
        let mut energy = 0.;
        for x in frame {
            self.peak = self.peak.max(x.abs());
            self.clipped += usize::from(x.abs() >= 0.995);
            energy += x * x;
        }
        self.floor = self.floor.min((energy / frame.len() as f32).sqrt());
        self.frames += 1;
        self.count += frame.len();
        if self.frames % 10 == 1 {
            *STATS.lock().unwrap_or_else(|e| e.into_inner()) = (
                self.peak,
                self.floor,
                self.clipped as f32 / self.count as f32,
            );
        }
        if let Some(tx) = &self.writer {
            if tx
                .try_send(frame.iter().map(|v| (v * 32767.) as i16).collect())
                .is_err()
            {
                log::warn!("Checkpoint writer fell behind");
                self.writer = None;
            }
        }
    }
}
pub fn files(app: &AppHandle) -> Result<Vec<String>, String> {
    let active = format!("take-{}-", std::process::id());
    let mut files = vec![];
    for entry in fs::read_dir(directory(app)?).map_err(err)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("take-")
            && !name.starts_with(&active)
            && name.ends_with(".pcm")
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            files.push(name);
        }
    }
    Ok(files)
}
pub fn recover(app: &AppHandle, name: &str, discard: bool) -> Result<(), String> {
    if private() || !files(app)?.iter().any(|f| f == name) {
        return Err("unavailable".into());
    }
    let path = directory(app)?.join(name);
    if !discard {
        let history = app.state::<Arc<HistoryManager>>();
        let filename = format!("recovered-{}.wav", chrono::Utc::now().timestamp_micros());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(history.recordings_dir().join(&filename), spec)
            .map_err(err)?;
        use std::io::Read;
        let mut data = std::io::BufReader::new(fs::File::open(&path).map_err(err)?);
        let mut sample = [0; 2];
        loop {
            match data.read_exact(&mut sample) {
                Ok(()) => wav.write_sample(i16::from_le_bytes(sample)).map_err(err)?,
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(err(e)),
            }
        }
        wav.finalize().map_err(err)?;
        history
            .save_entry(filename, String::new(), false, None, None, None)
            .map_err(err)?;
    }
    fs::remove_file(path).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calculates_signal_from_raw_frames() {
        let mut monitor = Monitor {
            floor: 1.,
            ..Default::default()
        };
        monitor.push(&[0.01, -0.01]);
        monitor.push(&[1., -1.]);
        assert_eq!(monitor.clipped, 2);
        assert_eq!(monitor.peak, 1.);
        assert!((monitor.floor - 0.01).abs() < 1e-6);
    }
}
