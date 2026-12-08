//! Audio tracks through AVFoundation: an `AVAssetReaderAudioMixOutput` on the first audio track
//! decodes, resamples and mixes down to interleaved stereo f32 at the asked rate.
use super::CHANNELS;
use crate::avf::{ns_error, objc_try, reader_failure, url_asset};
use anyhow::{Context, Result, bail, ensure};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetReader, AVAssetReaderAudioMixOutput, AVAssetTrack, AVMediaTypeAudio, AVURLAsset};
use objc2_avf_audio::{
    AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey,
    AVSampleRateKey,
};
use objc2_core_media::{CMTime, CMTimeRange, kCMTimePositiveInfinity};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use std::path::Path;
use std::ptr::NonNull;

/// `kAudioFormatLinearPCM` ('lpcm').
const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");

fn first_audio_track(asset: &AVURLAsset) -> Result<Option<Retained<AVAssetTrack>>> {
    let audio = unsafe { AVMediaTypeAudio }.context("AVMediaTypeAudio")?;
    #[allow(deprecated)] // the async loader needs a run loop; the synchronous one is fine on decoder threads
    let tracks = objc_try("tracks", || unsafe { asset.tracksWithMediaType(audio) })?;
    Ok(tracks.firstObject())
}

/// True when `path` has an audio track AVFoundation can read.
pub(super) fn has_track(path: &Path) -> bool {
    autoreleasepool(|_| url_asset(path).and_then(|a| first_audio_track(&a)).is_ok_and(|t| t.is_some()))
}

/// One running reader and its output; cancelled when dropped.
struct Running {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderAudioMixOutput>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = autoreleasepool(|_| objc_try("cancelReading", || unsafe { self.reader.cancelReading() }));
    }
}

pub(super) struct Reader {
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    rate: u32,
    run: Running,
}

// SAFETY: the AVFoundation objects are used by one thread at a time (the voice's decoder thread).
unsafe impl Send for Reader {}

impl Reader {
    /// The first audio track as stereo f32 at `rate` Hz, and its duration (0 when unknown).
    pub(super) fn open(path: &Path, rate: u32) -> Result<(Reader, f64)> {
        ensure!(rate > 0, "sample rate 0");
        autoreleasepool(|_| {
            let asset = url_asset(path)?;
            let track = first_audio_track(&asset)?.with_context(|| format!("{}: no audio track", path.display()))?;
            #[allow(deprecated)]
            let duration = unsafe { asset.duration().seconds() };
            let run = start(&asset, &track, rate, 0.0).with_context(|| format!("cannot decode the audio of {}", path.display()))?;
            let duration = if duration.is_finite() && duration > 0.0 { duration } else { 0.0 };
            Ok((Reader { asset, track, rate, run }, duration))
        })
    }

    /// Next decoded block and its time in the file (seconds); None at the end.
    pub(super) fn read(&mut self) -> Result<Option<(Vec<f32>, f64)>> {
        autoreleasepool(|_| loop {
            let Some(sample) = objc_try("copyNextSampleBuffer", || unsafe { self.run.output.copyNextSampleBuffer() })? else {
                if let Some(e) = reader_failure(&self.run.reader) {
                    return Err(e);
                }
                return Ok(None);
            };
            let Some(block) = (unsafe { sample.data_buffer() }) else { continue };
            let len = unsafe { block.data_length() };
            // Whole stereo frames of f32.
            let n = len / 4 / CHANNELS * CHANNELS;
            if n == 0 {
                continue;
            }
            let mut data = vec![0f32; n];
            let r = unsafe { block.copy_data_bytes(0, n * 4, NonNull::new(data.as_mut_ptr()).unwrap().cast()) };
            ensure!(r == 0, "CMBlockBufferCopyDataBytes failed ({r})");
            let pts = unsafe { sample.presentation_time_stamp().seconds() };
            return Ok(Some((data, if pts.is_finite() { pts } else { 0.0 })));
        })
    }

    /// Continues from `secs` in the file.
    pub(super) fn seek(&mut self, secs: f64) -> Result<()> {
        let run = autoreleasepool(|_| start(&self.asset, &self.track, self.rate, secs.max(0.0)))?;
        self.run = run; // the old reader is cancelled here
        Ok(())
    }
}

fn start(asset: &AVURLAsset, track: &AVAssetTrack, rate: u32, from: f64) -> Result<Running> {
    let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(asset) }.map_err(|e| ns_error(&e))?;
    let key = |k: Option<&'static NSString>| k.context("AVFAudio settings key missing");
    let (yes, no) = (NSNumber::numberWithBool(true), NSNumber::numberWithBool(false));
    let (format, sr, ch, bits) = (
        NSNumber::numberWithUnsignedInt(LINEAR_PCM),
        NSNumber::numberWithDouble(rate as f64),
        NSNumber::numberWithInt(CHANNELS as i32),
        NSNumber::numberWithInt(32),
    );
    let keys = unsafe {
        [
            key(AVFormatIDKey)?,
            key(AVSampleRateKey)?,
            key(AVNumberOfChannelsKey)?,
            key(AVLinearPCMBitDepthKey)?,
            key(AVLinearPCMIsFloatKey)?,
            key(AVLinearPCMIsBigEndianKey)?,
            key(AVLinearPCMIsNonInterleaved)?,
        ]
    };
    let values: [&AnyObject; 7] = [&format, &sr, &ch, &bits, &yes, &no, &no];
    let settings = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    let tracks = NSArray::from_slice(&[track]);
    let output = objc_try("audio mix output", || unsafe {
        AVAssetReaderAudioMixOutput::assetReaderAudioMixOutputWithAudioTracks_audioSettings(&tracks, Some(&settings))
    })?;
    unsafe { output.setAlwaysCopiesSampleData(false) };
    ensure!(unsafe { reader.canAddOutput(&output) }, "AVAssetReader cannot output {rate} Hz stereo float for this track");
    objc_try("addOutput", || unsafe { reader.addOutput(&output) })?;
    if from > 0.0 {
        let range = unsafe { CMTimeRange::new(CMTime::with_seconds(from, rate as i32), kCMTimePositiveInfinity) };
        objc_try("setTimeRange", || unsafe { reader.setTimeRange(range) })?;
    }
    let run = Running { reader, output };
    if !objc_try("startReading", || unsafe { run.reader.startReading() })? {
        let why = unsafe { run.reader.error() }.map(|e| ns_error(&e).to_string()).unwrap_or_else(|| "unknown error".into());
        bail!("AVAssetReader could not start: {why}");
    }
    Ok(run)
}
