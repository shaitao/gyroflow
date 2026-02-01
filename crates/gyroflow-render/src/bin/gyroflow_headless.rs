// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright © 2024

#![recursion_limit="4096"]

use argh::FromArgs;
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};

use gyroflow_core::filesystem;
use gyroflow_render as rendering;
use gyroflow_render::options::RenderOptions;

/// Headless gyroflow renderer (video + gyro -> output video)
#[derive(FromArgs)]
struct Opts {
    /// input video file
    #[argh(option)]
    video: String,

    /// gyro/telemetry file (optional, defaults to video if embedded)
    #[argh(option)]
    gyro: Option<String>,

    /// output file path (optional, defaults to input name + _stabilized)
    #[argh(option)]
    output: Option<String>,

    /// output codec, e.g. "H.264/AVC", "H.265/HEVC", "ProRes"
    #[argh(option, default = "\"H.264/AVC\".to_string()")]
    codec: String,

    /// bitrate in Mbps (default: input bitrate)
    #[argh(option, default = "0.0")]
    bitrate: f64,

    /// output width (default: input width)
    #[argh(option)]
    width: Option<usize>,

    /// output height (default: input height)
    #[argh(option)]
    height: Option<usize>,

    /// disable audio in output
    #[argh(switch)]
    no_audio: bool,

    /// enable GPU encoding (if available)
    #[argh(switch)]
    use_gpu: bool,

    /// optional rendering device name (e.g. "apple m", "nvidia")
    #[argh(option)]
    rendering_device: Option<String>,
}

fn main() {
    let _ = simplelog::SimpleLogger::init(log::LevelFilter::Info, simplelog::Config::default());
    let opts: Opts = argh::from_env();

    if let Some(name) = opts.rendering_device.as_ref() {
        rendering::set_gpu_type_from_name(name);
    }
    rendering::init_log();

    let video_url = filesystem::path_to_url(&opts.video);
    let gyro_url = opts.gyro.as_ref().map(|v| filesystem::path_to_url(v)).unwrap_or_default();

    let info = match rendering::VideoProcessor::get_video_info(&video_url) {
        Ok(info) => info,
        Err(e) => {
            log::error!("Failed to read video info: {e}");
            return;
        }
    };

    let stab = Arc::new(gyroflow_core::StabilizationManager::default());
    stab.init_from_video_data(info.duration_ms, info.fps, info.frame_count, (info.width as usize, info.height as usize));
    stab.set_video_rotation(((360 - info.rotation) % 360) as f64);
    stab.params.write().video_created_at = info.created_at;

    let gyro_source_url = if gyro_url.is_empty() { &video_url } else { &gyro_url };
    {
        let base = filesystem::get_engine_base();
        match filesystem::open_file(&base, gyro_source_url, false, false) {
            Ok(mut file) => {
                let _ = stab.load_gyro_data(
                    file.get_file(),
                    file.size,
                    gyro_source_url,
                    gyro_url.is_empty(),
                    &Default::default(),
                    |_| (),
                    Arc::new(AtomicBool::new(false)),
                );
            }
            Err(e) => {
                log::error!("Failed to open gyro source: {e:?}");
                return;
            }
        }
    }

    let input_filename = filesystem::get_filename(&video_url);
    let mut render_options = RenderOptions::default();
    render_options.codec = opts.codec;
    render_options.output_width = opts.width.unwrap_or(info.width as usize);
    render_options.output_height = opts.height.unwrap_or(info.height as usize);
    render_options.bitrate = if opts.bitrate > 0.0 { opts.bitrate } else { info.bitrate };
    render_options.use_gpu = opts.use_gpu;
    render_options.audio = !opts.no_audio;
    render_options.input_filename = input_filename.clone();
    render_options.input_url = video_url.clone();

    if let Some(out) = opts.output.as_ref() {
        let out_url = filesystem::path_to_url(out);
        let folder = filesystem::get_folder(&out_url);
        let filename = filesystem::get_filename(&out_url);
        if !folder.is_empty() {
            render_options.output_folder = folder;
        }
        if !filename.is_empty() {
            render_options.output_filename = filename;
        }
    }

    if render_options.output_folder.is_empty() {
        render_options.output_folder = filesystem::get_folder(&video_url);
    }
    if render_options.output_filename.is_empty() {
        let suffix = "_stabilized";
        render_options.output_filename = default_output_filename(&input_filename, suffix, &render_options);
    }

    if let Some(output_dim) = stab.lens.read().output_dimension.clone() {
        if opts.width.is_none() {
            render_options.output_width = output_dim.w;
        }
        if opts.height.is_none() {
            render_options.output_height = output_dim.h;
        }
    }

    stab.set_size(info.width as usize, info.height as usize);
    stab.set_output_size(render_options.output_width, render_options.output_height);
    stab.recompute_blocking();

    let input_file = gyroflow_core::InputFile {
        url: video_url.clone(),
        ..Default::default()
    };
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let pause_flag = Arc::new(AtomicBool::new(false));

    let last_percent = Arc::new(AtomicUsize::new(0));
    let last_percent2 = last_percent.clone();
    let result = rendering::render(
        stab,
        |(progress, current, total, finished, _is_conversion)| {
            if total > 0 {
                let percent = (progress * 100.0).floor() as usize;
                let prev = last_percent2.load(Ordering::Relaxed);
                if percent > prev {
                    last_percent2.store(percent, Ordering::Relaxed);
                    log::info!("Progress: {}% ({}/{})", percent, current, total);
                }
            }
            if finished {
                log::info!("Render finished");
            }
        },
        &input_file,
        &render_options,
        -1,
        None,
        cancel_flag,
        pause_flag,
        |_| (),
    );

    if let Err(e) = result {
        log::error!("Render failed: {e:?}");
    }
}

fn default_output_filename(input_filename: &str, suffix: &str, render_options: &RenderOptions) -> String {
    let mut filename = input_filename.to_string();
    if let Some(pos) = filename.rfind('.') {
        filename = filename[..pos].to_owned();
    }

    let mut ext = match render_options.codec.as_ref() {
        "ProRes" => ".mov",
        "DNxHD" => ".mov",
        "CineForm" => ".mov",
        "EXR Sequence" => "_%05d.exr",
        "PNG Sequence" => "_%05d.png",
        _ => ".mp4",
    };
    if ext == ".mp4" && render_options.preserve_other_tracks {
        ext = ".mov";
    }

    format!("{filename}{suffix}{ext}")
}
