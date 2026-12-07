#[cfg(all(
    not(test),
    feature = "dynamic-linking",
    any(target_os = "macos", target_os = "linux"), not(target_feature = "crt-static"),
))]
use fframes_dylib as _;
use fframes::{CombinedMediaProvider, EncoderOptions, MediaDirectory, MediaProvider, RenderOptions, StaticMediaProvider, cli};
use fframes_skia_renderer::{
    SkiaFFramesRenderer, SkiaPipelineConcurrencyPolicy, SkiaPipelineConfig,
    metal::SkiaMetalCtx,
};
use launch_demos::{Demo, HEIGHT, LaunchDemosMedia, LaunchDemosVideo, WIDTH};
use fframes::cli::clap; // the derive below expands to `clap::...`
use std::process::ExitCode;

/// Flags of this video next to the standard ones of `fframes::cli` (render, frame, strip,
/// inspect, audio, ...). Run `cargo run --release -- --help`.
#[derive(Debug, clap::Args)]
struct VideoArgs {
    /// answers, clipboard, snippets, define, emoji, system, ports or themes.
    #[arg(long, default_value = "answers", global = true)]
    demo: String,
}

fn main() -> ExitCode {
    let args = cli::parse::<VideoArgs>();
    let media = LaunchDemosMedia::prepare().expect("media");
    // The recordings from demos/record.sh, read at runtime (compiled-in media can't hold video).
    let footage_dir = MediaDirectory::read_folder(concat!(env!("CARGO_MANIFEST_DIR"), "/footage"))
        .expect("footage folder (run demos/record.sh)");
    let footage = footage_dir.process_media_source().expect("footage");
    let all_media = CombinedMediaProvider::from([&media as &dyn MediaProvider, &footage]);
    let Some(demo) = Demo::parse(&args.app.demo) else {
        eprintln!("unknown --demo {:?}", args.app.demo);
        return ExitCode::from(2);
    };
    let video = LaunchDemosVideo::new(&media, demo);
    let gpu = SkiaMetalCtx::new(WIDTH, HEIGHT).expect("GPU context");

    cli::new(
        &video,
        RenderOptions {
            media: Some(&all_media),
            video_encoder_options: EncoderOptions {
                preferred_encoder: Some("libx264"),
                codec_params: Some(&[("crf", "20"), ("preset", "medium"), ("tune", "animation")]),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .args(args)
    // Frame previews (frame, strip, onion) render with the same Skia backend.
    .backend(
        SkiaFFramesRenderer::new_metal(
            &gpu,
            SkiaPipelineConfig {
                concurrency_policy: SkiaPipelineConcurrencyPolicy::MaxPerformance,
                ..Default::default()
            },
        )
        .expect("skia renderer"),
    )
    // `preview` opens the real-time GPU player.
    .preview(fframes_native_player::cli_preview)
    .run()
}
