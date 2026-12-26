//! The sound of a recording on Windows. ffmpeg has nothing to listen with there, so it is given
//! what the devices hear, as it comes.

#![allow(unsafe_code)]

use std::path::Path;
use std::process::Command;
use std::ptr::null_mut;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{io, slice, thread};

use veil_core::AudioMode;
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_SERVICE_NOT_RUNNING,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{Error, HRESULT};

use super::track::{RATE, SIDES, Track};
use crate::companion::{Companion, Input};
use crate::ffmpeg;

/// Record it into the Matroska file `into`, whose times are those of the clock. `None` when none
/// is wanted.
pub(super) fn record(mode: AudioMode, into: &Path) -> Result<Option<Companion>, String> {
    let devices: &[Device] = match mode {
        AudioMode::None => return Ok(None),
        AudioMode::System => &[Device::Output],
        AudioMode::Mic => &[Device::Microphone],
        AudioMode::Both => &[Device::Output, Device::Microphone],
    };
    let into = into.to_path_buf();
    let (tell, told) = mpsc::channel();
    let begun = thread::Builder::new().name("veil-sound".into());
    let begun = begun.spawn(move || {
        let _com = Com::new();
        match begin(devices, &into) {
            Ok((ffmpeg, listener)) => {
                let _ = tell.send(Ok(ffmpeg));
                listener.listen();
            }
            Err(why) => {
                let _ = tell.send(Err(why));
            }
        }
    });
    begun.map_err(|err| err.to_string())?;
    let begun = told.recv().map_err(|err| err.to_string())?;
    begun.map(Some)
}

/// Why there is no sound any more.
pub(super) fn why_it_ended(sound: &Companion) -> String {
    let said = sound.last_words();
    said.unwrap_or_else(|| "ffmpeg ended by itself".into())
}

fn begin(devices: &[Device], into: &Path) -> Result<(Companion, Listener), String> {
    let ears = devices.iter().map(|device| {
        let open = device.open().map_err(|err| device.why_not(&err))?;
        Ok((*device, Some(open), Track::default()))
    });
    let ears = ears.collect::<Result<Vec<_>, String>>()?;
    let (began, since) = (Instant::now(), SystemTime::now());
    let ffmpeg = Companion::start(writer(devices.len(), since, into));
    let ffmpeg = ffmpeg.map_err(|err| err.to_string())?;
    let input = ffmpeg.input().ok_or("ffmpeg does not listen")?;
    Ok((
        ffmpeg,
        Listener {
            ears,
            input,
            began,
            written: 0,
        },
    ))
}

/// Writes what so many devices hear together into the Matroska file `into`, whose times go on from
/// `since`.
fn writer(devices: usize, since: SystemTime, into: &Path) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-y", "-v", "error"]);
    command.args(["-f", "f32le", "-ar", &RATE.to_string()]);
    command.args(["-ac", &SIDES.to_string(), "-i", "pipe:0"]);
    if devices > 1 {
        // As loud as each of them alone, short of too loud.
        command.args(["-af", "alimiter=level=0"]);
    }
    command.args(ffmpeg::sound("a").split(' '));
    let since = since.duration_since(UNIX_EPOCH).unwrap_or_default();
    command.args(["-output_ts_offset", &format!("{:.6}", since.as_secs_f64())]);
    // Not much is lost if it is killed.
    command.args(["-cluster_time_limit", "1000", "-flush_packets", "1"]);
    command.arg(into);
    command
}

#[derive(Clone, Copy)]
enum Device {
    /// Whatever is heard at the time.
    Output,
    Microphone,
}

impl Device {
    /// The one in use, and what Windows calls it.
    fn in_use(self) -> Result<(IMMDevice, String), Error> {
        let flow = match self {
            Self::Output => eRender,
            Self::Microphone => eCapture,
        };
        // SAFETY: the name is read before it is given back, and not after that.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
            let id = device.GetId()?;
            let name = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.as_ptr().cast()));
            Ok((device, name))
        }
    }

    /// Begin to listen to the one in use.
    fn open(self) -> Result<Ear, Error> {
        const FLOAT: u16 = 3;
        const SAMPLE: u16 = size_of::<f32>() as u16;
        let format = WAVEFORMATEX {
            wFormatTag: FLOAT,
            nChannels: SIDES as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(SIDES as u16 * SAMPLE),
            nBlockAlign: SIDES as u16 * SAMPLE,
            wBitsPerSample: SAMPLE * 8,
            cbSize: 0,
        };
        // Whatever the device has is made into that.
        let converted =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let flags = match self {
            Self::Output => converted | AUDCLNT_STREAMFLAGS_LOOPBACK,
            Self::Microphone => converted,
        };
        let kept = KEPT.as_nanos() as i64 / 100;
        let (device, name) = self.in_use()?;
        // SAFETY: the format is there for as long as the call takes, and nothing else is passed.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, kept, 0, &format, None)?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Ear {
                name,
                client,
                packets,
            })
        }
    }

    fn why_not(self, err: &Error) -> String {
        const MISSING: HRESULT = ERROR_NOT_FOUND.to_hresult();
        let why = match (self, err.code()) {
            (Self::Output, MISSING) => "there are no speakers or headphones",
            (Self::Microphone, MISSING) => "there is no microphone",
            (Self::Microphone, E_ACCESSDENIED) => {
                "Windows keeps the microphone from Veil: see Privacy & security, Microphone in its \
                 settings"
            }
            (Self::Output, AUDCLNT_E_DEVICE_IN_USE) => "another program has the speakers to itself",
            (Self::Microphone, AUDCLNT_E_DEVICE_IN_USE) => {
                "another program has the microphone to itself"
            }
            (_, AUDCLNT_E_SERVICE_NOT_RUNNING) => "the service Windows Audio is not running",
            _ => return err.to_string(),
        };
        why.into()
    }
}

/// How long Windows keeps what was heard for Veil to come and get it.
const KEPT: Duration = Duration::from_secs(1);

/// A device that is listened to.
struct Ear {
    name: String,
    client: IAudioClient,
    packets: IAudioCaptureClient,
}

impl Ear {
    /// Add what it has heard since the last time to `heard`.
    fn listen(&self, heard: &mut Vec<f32>) -> Result<(), Error> {
        // SAFETY: Windows says how many samples there are at `data`, which are its own until they
        // are given back.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags) = (null_mut(), 0, 0);
                self.packets
                    .GetBuffer(&mut data, &mut count, &mut flags, None, None)?;
                let samples = count as usize * SIDES;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    heard.resize(heard.len() + samples, 0.0);
                } else if !data.is_null() {
                    heard.extend(slice::from_raw_parts(data.cast::<f32>(), samples));
                }
                self.packets.ReleaseBuffer(count)?;
            }
        }
        Ok(())
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: no arguments. One that has stopped already says so.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Gives ffmpeg what the devices hear. Places are counted as in `Track`.
struct Listener {
    /// Without an ear while there is no such device.
    ears: Vec<(Device, Option<Ear>, Track)>,
    input: Input,
    began: Instant,
    written: u64,
}

impl Listener {
    /// Until ffmpeg has enough or is gone.
    fn listen(mut self) {
        const EVERY: Duration = Duration::from_millis(20);
        /// What is heard gets here a bit later.
        const LATE: Duration = Duration::from_millis(100);
        const LOOK_EVERY: Duration = Duration::from_secs(1);
        let mut heard = Vec::new();
        let mut looked = Instant::now();
        loop {
            let is_enough = self.input.is_enough();
            let elapsed = self.began.elapsed();
            // Nobody kept what is older than that, as after the computer was asleep.
            let lost = elapsed.saturating_sub(KEPT + LATE);
            if self.write_until(place(lost)).is_err() {
                return;
            }
            if looked.elapsed() > LOOK_EVERY {
                self.follow_the_devices();
                looked = Instant::now();
            }
            for (_, ear, track) in &mut self.ears {
                heard.clear();
                if let Some(open) = ear
                    && open.listen(&mut heard).is_err()
                {
                    *ear = None;
                }
                if !heard.is_empty() {
                    track.hear(&heard, place(self.began.elapsed()));
                }
            }
            let late = if is_enough { Duration::ZERO } else { LATE };
            let until = place(elapsed.saturating_sub(late));
            if self.write_until(until).is_err() || is_enough {
                return;
            }
            thread::sleep(EVERY);
        }
    }

    /// Listen to the devices that are in use by now: headphones come and go.
    fn follow_the_devices(&mut self) {
        for (device, ear, _) in &mut self.ears {
            let in_use = device.in_use().map(|(_, name)| name).unwrap_or_default();
            if ear.as_ref().is_none_or(|ear| ear.name != in_use) {
                *ear = device.open().ok();
            }
        }
    }

    /// What was heard until `until`, a second at a time at most.
    fn write_until(&mut self, until: u64) -> io::Result<()> {
        while self.written < until {
            let to = until.min(self.written + u64::from(RATE));
            let mut sum = vec![0.0; (to - self.written) as usize * SIDES];
            for (_, _, track) in &mut self.ears {
                track.add_until(to, &mut sum);
            }
            let bytes: Vec<u8> = sum.iter().flat_map(|sample| sample.to_le_bytes()).collect();
            self.input.give(&bytes)?;
            self.written = to;
        }
        Ok(())
    }
}

fn place(time: Duration) -> u64 {
    (time.as_micros() * u128::from(RATE) / 1_000_000) as u64
}

/// What this thread needs to talk to the devices, for as long as it is there.
struct Com;

impl Com {
    fn new() -> Self {
        // SAFETY: this is a thread of its own. If it fails, so does what comes next, and tells.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: what was had from it is gone by now.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::samples::{Folder, probed};

    #[test]
    fn what_is_heard_has_the_times_of_the_clock() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let into = folder.file("sound.mka");
        let since = UNIX_EPOCH + Duration::from_millis(1_798_226_900_500);
        let ffmpeg = Companion::start(writer(2, since, &into)).unwrap();
        let mut input = ffmpeg.input().unwrap();
        let a_second = RATE as usize * SIDES * size_of::<f32>();
        input.give(&vec![0; a_second]).unwrap();
        assert!(!input.is_enough());
        ffmpeg.ask_to_stop();
        assert!(input.is_enough());
        drop(input);
        assert!(ffmpeg.wait(Duration::from_secs(20)));
        assert_eq!(probed(&into, "format=start_time"), "1798226900.500000");
    }
}
