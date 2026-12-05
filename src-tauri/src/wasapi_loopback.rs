//! Windows WASAPI loopback capture ("what you hear") feeding raw s16le PCM.
//!
//! A shared TCP listener lets FFmpeg pull desktop audio as a raw input
//! (`-f s16le -i tcp://127.0.0.1:PORT`), mirroring how PulseAudio monitor
//! sources work on Linux. Each accepted connection gets its own WASAPI
//! loopback client on the default render endpoint.

use anyhow::{Context, Result};
use std::io::Write;
use std::net::TcpListener;
use std::sync::OnceLock;
use std::thread::JoinHandle;

#[derive(Debug, Clone, Copy)]
pub struct LoopbackFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

struct Server {
    port: u16,
    format: LoopbackFormat,
    _accept_thread: JoinHandle<()>,
}

static SERVER: OnceLock<Server> = OnceLock::new();

/// Starts (once) the loopback TCP server and returns `(port, pcm format)`.
pub fn ensure_server() -> Result<(u16, LoopbackFormat)> {
    if let Some(server) = SERVER.get() {
        return Ok((server.port, server.format));
    }

    let format = probe_mix_format().unwrap_or(LoopbackFormat {
        sample_rate: 48000,
        channels: 2,
    });

    let listener = TcpListener::bind("127.0.0.1:0")
        .context("No se pudo abrir el socket local de audio WASAPI")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();

    let accept_thread = std::thread::Builder::new()
        .name("pingulive-wasapi-accept".to_string())
        .spawn(move || accept_loop(listener))
        .context("No se pudo iniciar el hilo WASAPI")?;

    let server = Server {
        port,
        format,
        _accept_thread: accept_thread,
    };
    // Another thread may have won the race; keep whichever is stored.
    let stored = SERVER.get_or_init(|| server);
    Ok((stored.port, stored.format))
}

fn accept_loop(listener: TcpListener) {
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                std::thread::spawn(move || {
                    let _ = stream.set_nodelay(true);
                    let mut writer = stream;
                    if let Err(error) = capture_to_writer(&mut writer) {
                        tracing::debug!("WASAPI loopback terminó: {error:#}");
                    }
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
}

/// Captures loopback audio and writes interleaved s16le PCM to `writer`.
/// Returns when the writer fails or WASAPI stops delivering packets.
pub fn capture_to_writer(writer: &mut dyn Write) -> Result<()> {
    capture_impl(|pcm| {
        writer.write_all(pcm).is_ok()
    })
    .context("Error en captura WASAPI loopback")
}

/// Captures loopback audio, invoking `handler` with each s16le chunk.
/// The handler returns `false` to stop.
pub fn capture_with_handler(handler: &mut dyn FnMut(&[u8]) -> bool) -> Result<()> {
    capture_impl(|pcm| handler(pcm)).context("Error en captura WASAPI loopback")
}

fn capture_impl(mut emit: impl FnMut(&[u8]) -> bool) -> Result<()> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .context("No se pudo crear el enumerador de audio WASAPI")?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .context("No hay dispositivo de audio de salida predeterminado")?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .context("No se pudo activar IAudioClient")?;

        let fmt_ptr = client
            .GetMixFormat()
            .context("No se pudo obtener el formato mix WASAPI")?;
        let mix = parse_wave_format(&*fmt_ptr);
        let init = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            2_000_000, // 200 ms de búfer
            0,
            fmt_ptr,
            None,
        );
        CoTaskMemFree(Some(fmt_ptr as *const _));
        init.context("No se pudo inicializar el cliente WASAPI loopback")?;

        let capture: IAudioCaptureClient = client
            .GetService()
            .context("No se pudo obtener IAudioCaptureClient")?;
        client.Start().context("No se pudo iniciar WASAPI")?;

        let channels = mix.channels.max(1) as usize;
        let mut pcm_scratch: Vec<u8> = Vec::new();

        loop {
            let packet_size = capture
                .GetNextPacketSize()
                .context("GetNextPacketSize falló")?;
            if packet_size == 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }

            loop {
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .context("GetBuffer falló")?;
                if frames > 0 {
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 {
                        // Buffer silencioso: emitir zeros s16le del tamaño del paquete.
                        pcm_scratch.clear();
                        pcm_scratch.resize(frames as usize * channels * 2, 0);
                        if !emit(&pcm_scratch) {
                            let _ = capture.ReleaseBuffer(frames);
                            let _ = client.Stop();
                            return Ok(());
                        }
                    } else {
                        let len = frames as usize * channels * mix.bytes_per_sample;
                        let slice = std::slice::from_raw_parts(data, len);
                        pcm_scratch.clear();
                        convert_to_s16le(slice, &mix, &mut pcm_scratch);
                        if !emit(&pcm_scratch) {
                            let _ = capture.ReleaseBuffer(frames);
                            let _ = client.Stop();
                            return Ok(());
                        }
                    }
                }
                capture
                    .ReleaseBuffer(frames)
                    .context("ReleaseBuffer falló")?;

                let next = capture
                    .GetNextPacketSize()
                    .context("GetNextPacketSize falló")?;
                if next == 0 {
                    break;
                }
            }
        }
    }
}

// Constantes WAVEFORMAT estables (evita tirar de Media::Multimedia/KernelStreaming).
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;

struct MixFormat {
    channels: u16,
    bytes_per_sample: usize, // bytes por muestra por canal en el formato origen
    is_float: bool,
    bits: u16,
}

unsafe fn parse_wave_format(fmt: &windows::Win32::Media::Audio::WAVEFORMATEX) -> MixFormat {
    use windows::Win32::Media::Audio::*;
    let tag = fmt.wFormatTag;
    // WAVEFORMATEXTENSIBLE: el tag real está en SubFormat.
    if tag == WAVE_FORMAT_EXTENSIBLE {
        let ext = &*(fmt as *const WAVEFORMATEX as *const WAVEFORMATEXTENSIBLE);
        let guid = ext.SubFormat;
        // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
        let is_float_guid = guid.data1 == 3
            && guid.data2 == 0
            && guid.data3 == 0x10
            && guid.data4 == [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];
        // KSDATAFORMAT_SUBTYPE_PCM = {00000001-0000-0010-8000-00aa00389b71}
        let is_pcm_guid = guid.data1 == 1
            && guid.data2 == 0
            && guid.data3 == 0x10
            && guid.data4 == [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];
        return MixFormat {
            channels: fmt.nChannels,
            bytes_per_sample: (fmt.wBitsPerSample as usize / 8).max(1),
            is_float: is_float_guid,
            bits: if is_pcm_guid { fmt.wBitsPerSample } else { 32 },
        };
    }
    MixFormat {
        channels: fmt.nChannels,
        bytes_per_sample: (fmt.wBitsPerSample as usize / 8).max(1),
        is_float: tag == WAVE_FORMAT_IEEE_FLOAT,
        bits: fmt.wBitsPerSample,
    }
}

fn probe_mix_format() -> Option<LoopbackFormat> {
    // Best-effort: open the device briefly to read the mix format.
    unsafe {
        use windows::Win32::Media::Audio::*;
        use windows::Win32::System::Com::*;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let fmt_ptr = client.GetMixFormat().ok()?;
        let fmt = &*fmt_ptr;
        let result = LoopbackFormat {
            sample_rate: fmt.nSamplesPerSec,
            channels: fmt.nChannels,
        };
        CoTaskMemFree(Some(fmt_ptr as *const _));
        Some(result)
    }
}

/// Converts interleaved samples in the WASAPI mix format to interleaved s16le.
fn convert_to_s16le(input: &[u8], mix: &MixFormat, out: &mut Vec<u8>) {
    let channels = mix.channels as usize;
    let sample_bytes = mix.bytes_per_sample;
    let frames = input.len() / (channels * sample_bytes);
    out.reserve(frames * channels * 2);

    for f in 0..frames {
        for c in 0..channels {
            let off = f * channels * sample_bytes + c * sample_bytes;
            let sample = &input[off..off + sample_bytes];
            let v: i16 = if mix.is_float {
                let bits = u32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                let f = f32::from_bits(bits);
                (f.clamp(-1.0, 1.0) * 32767.0).round() as i16
            } else {
                match mix.bits {
                    16 => i16::from_le_bytes([sample[0], sample[1]]),
                    24 => {
                        let v = (sample[0] as i32)
                            | ((sample[1] as i32) << 8)
                            | ((sample[2] as i32) << 16);
                        let v = if v & 0x800000 != 0 { v | !0xFFFFFF } else { v };
                        (v >> 8) as i16
                    }
                    32 => {
                        let v = i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                        (v >> 16) as i16
                    }
                    _ => 0,
                }
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

