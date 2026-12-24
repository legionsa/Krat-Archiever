use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::{Args, Parser, Subcommand, ValueEnum};
use krat_core::{
    analyze_paths, human_bytes, AnalysisReport, AnalyzeOptions, ArchiveInfo, CancelToken,
    CreateOptions, ExtractOptions, Format, Preset, Progress, ProgressSink, SecurityLimits,
    TestReport,
};
use krat_formats::{create_archive, extract_archive, list_archive, test_archive};

#[derive(Parser)]
#[command(
    name = "krat",
    version,
    about = "Krat: a memory-safe archiver continuing the KGB Archiver legacy",
    long_about = "Krat reads and writes .zip, .7z, .kgb and (optionally) .zpaq, reads .rar, forecasts compressibility and RAM before you compress, and guards extraction against hostile archives."
)]
struct Cli {
    #[arg(
        short = 'p',
        long,
        global = true,
        env = "KRAT_PASSWORD",
        hide_env_values = true
    )]
    password: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Print machine-readable JSON where supported"
    )]
    json: bool,
    #[arg(short, long, global = true, help = "Suppress progress output")]
    quiet: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Forecast entropy, dedup, size and RAM before compressing")]
    Analyze(AnalyzeArgs),
    #[command(name = "l", visible_alias = "list", about = "List archive contents")]
    List(ListArgs),
    #[command(
        name = "t",
        visible_alias = "test",
        about = "Verify archive integrity without writing files"
    )]
    Test(TestArgs),
    #[command(
        name = "x",
        visible_alias = "extract",
        about = "Extract an archive safely"
    )]
    Extract(ExtractArgs),
    #[command(name = "c", visible_alias = "create", about = "Create an archive")]
    Create(CreateArgs),
}

#[derive(Args)]
struct AnalyzeArgs {
    #[arg(required = true, value_name = "PATH")]
    paths: Vec<PathBuf>,
    #[arg(
        long,
        default_value_t = 64,
        help = "Entropy sample budget in MiB (default: 64)"
    )]
    sample_mb: u64,
}

#[derive(Args)]
struct ListArgs {
    #[arg(value_name = "ARCHIVE")]
    archive: PathBuf,
}

#[derive(Args)]
struct TestArgs {
    #[arg(value_name = "ARCHIVE")]
    archive: PathBuf,
}

#[derive(Args)]
struct ExtractArgs {
    #[arg(value_name = "ARCHIVE")]
    archive: PathBuf,
    #[arg(
        short,
        long,
        value_name = "DIR",
        help = "Output directory (default: ./<archive-name>)"
    )]
    output: Option<PathBuf>,
    #[arg(
        long = "select",
        value_name = "ENTRY",
        help = "Extract only this entry (repeatable)"
    )]
    select: Vec<String>,
    #[arg(long, help = "Do not overwrite existing files")]
    no_overwrite: bool,
    #[arg(long, help = "Allow safe relative symlinks stored in the archive")]
    allow_symlinks: bool,
    #[arg(
        long,
        value_name = "MiB",
        help = "Decompression-bomb total output cap in MiB (default: 65536)"
    )]
    max_total_mb: Option<u64>,
    #[arg(
        long,
        value_name = "RATIO",
        help = "Decompression-bomb expansion ratio cap (default: 400)"
    )]
    max_ratio: Option<u64>,
}

#[derive(Clone, Copy, ValueEnum)]
enum PresetArg {
    Compatible,
    Balanced,
    Extreme,
    #[value(name = "legacy-kgb")]
    LegacyKgb,
}

impl PresetArg {
    fn into_preset(self) -> Preset {
        match self {
            PresetArg::Compatible => Preset::Compatible,
            PresetArg::Balanced => Preset::Balanced,
            PresetArg::Extreme => Preset::Extreme,
            PresetArg::LegacyKgb => Preset::LegacyKgb,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum FormatArg {
    Zip,
    #[value(name = "7z")]
    SevenZip,
    Rar,
    Kgb,
    Zpaq,
}

impl FormatArg {
    fn into_format(self) -> Format {
        match self {
            FormatArg::Zip => Format::Zip,
            FormatArg::SevenZip => Format::SevenZip,
            FormatArg::Rar => Format::Rar,
            FormatArg::Kgb => Format::Kgb,
            FormatArg::Zpaq => Format::Zpaq,
        }
    }
}

#[derive(Args)]
struct CreateArgs {
    #[arg(required = true, value_name = "PATH")]
    sources: Vec<PathBuf>,
    #[arg(short, long, value_name = "ARCHIVE", help = "Destination archive path")]
    output: PathBuf,
    #[arg(
        long,
        value_enum,
        help = "Plain-language preset: compatible | balanced | extreme | legacy-kgb"
    )]
    preset: Option<PresetArg>,
    #[arg(
        long,
        value_enum,
        help = "Explicit format (overrides extension inference)"
    )]
    format: Option<FormatArg>,
    #[arg(
        short = 'm',
        long,
        value_name = "0-9",
        help = "Codec level: KGB -m0..-m9, 7z/ZIP 0..9, ZPAQ 0..5"
    )]
    level: Option<u8>,
}

#[derive(Clone)]
struct CliProgress {
    inner: Arc<Mutex<ProgressInner>>,
    enabled: bool,
    tty: bool,
}

struct ProgressInner {
    last_stage: String,
    line_open: bool,
}

impl CliProgress {
    fn new(enabled: bool) -> Self {
        let tty = std::io::stderr().is_terminal() && enabled;
        Self {
            inner: Arc::new(Mutex::new(ProgressInner {
                last_stage: String::new(),
                line_open: false,
            })),
            enabled,
            tty,
        }
    }

    fn sink(&self) -> ProgressSink {
        if !self.enabled {
            return ProgressSink::none();
        }
        let me = self.clone();
        ProgressSink::new(move |event| me.render(&event))
    }

    fn render(&self, event: &Progress) {
        if !self.tty && self.inner.lock().unwrap().last_stage == event.stage {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        let pct = if event.bytes_total > 0 {
            (event.bytes_done as f64 / event.bytes_total as f64 * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let mut line = format!(
            "{{ krat {} }}  {:<46} {:>5.1}%  {} / {}",
            event.kind,
            truncate(&event.stage, 46),
            pct,
            human_bytes(event.bytes_done),
            human_bytes(event.bytes_total)
        );
        if event.throughput_bps > 1.0 {
            line.push_str(&format!(
                "  {:.1} MB/s",
                event.throughput_bps / (1024.0 * 1024.0)
            ));
        }
        if let Some(eta) = event.eta_secs {
            line.push_str(&format!("  ETA {}", format_eta(eta)));
        }
        if let Some(path) = &event.current_path {
            line.push_str(&format!("  {}", tail(path, 44)));
        }
        if self.tty {
            eprint!("\r\x1b[2K{line}");
            let _ = std::io::stderr().flush();
            inner.line_open = true;
        } else {
            eprintln!("{line}");
        }
        inner.last_stage = event.stage.clone();
    }

    fn finish_line(&self) {
        let mut inner = self.inner.lock().unwrap();
        if self.tty && inner.line_open {
            eprintln!();
            inner.line_open = false;
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn tail(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let skip = text.chars().count() - (max.saturating_sub(1));
    format!("…{}", text.chars().skip(skip).collect::<String>())
}

fn format_eta(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn default_output_dir(archive: &Path) -> PathBuf {
    let stem = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("extracted");
    Path::new(".").join(stem)
}

fn print_analyze(report: &AnalysisReport) {
    println!("{{ krat analyze }}");
    println!("Path        {}", report.root);
    println!(
        "Contents    {} files · {} folders · {}",
        report.files,
        report.dirs,
        human_bytes(report.total_bytes)
    );
    println!(
        "Entropy     H0 {:.2} bits/byte · H1 {:.2} bits/byte (from {} sample)",
        report.order0_entropy,
        report.order1_entropy,
        human_bytes(report.sampled_bytes)
    );
    println!(
        "Dedup       {:.0}% duplicate content (rolling-hash CDC estimate) · ~{} unique",
        report.dedup_ratio * 100.0,
        human_bytes(report.unique_bytes_estimate)
    );
    println!("Tier        {}", report.compressibility_label);
    println!("            {}", report.compressibility_detail);
    println!();
    println!(
        "{:<12} {:<6} {:>12} {:>7} {:>10} {:>11}  {:<26}",
        "PRESET", "FORMAT", "EST. SIZE", "RATIO", "PACK RAM", "UNPACK RAM", "SPEED"
    );
    for estimate in &report.estimates {
        println!(
            "{:<12} {:<6} {:>12} {:>6.1}% {:>8.0} MB {:>9.0} MB  {:<26}{}",
            estimate.label,
            estimate.format.label(),
            human_bytes(estimate.estimated_bytes),
            estimate.estimated_ratio * 100.0,
            estimate.compress_ram_mb,
            estimate.extract_ram_mb,
            estimate.speed,
            if estimate.recommended {
                "  ← recommended"
            } else {
                ""
            }
        );
    }
    println!();
    println!(
        "Recommended  {} ({})",
        report.recommended.label(),
        report.recommended.format().label()
    );
    println!("             {}", report.recommendation);
    if !report.warnings.is_empty() {
        println!();
        for warning in &report.warnings {
            println!("! {warning}");
        }
    }
    println!();
    println!("Done in {} ms.", report.elapsed_ms);
}

fn print_archive_info(info: &ArchiveInfo) {
    let dirs = info.entries.iter().filter(|e| e.is_dir).count();
    println!("{{ krat list }}");
    println!(
        "Archive     {} · {} · {} · {}{}{}",
        info.path,
        info.format_label,
        human_bytes(info.archive_size),
        if info.solid {
            "solid"
        } else {
            "independent entries"
        },
        if info.encrypted { " · encrypted" } else { "" },
        match info.total_compressed {
            Some(compressed)
                if compressed > 0 && info.archive_size > 0 && compressed != info.archive_size =>
            {
                format!(" · payload {}", human_bytes(compressed))
            }
            _ => String::new(),
        }
    );
    println!(
        "Contents    {} files · {} folders · {} uncompressed",
        info.file_count(),
        dirs,
        human_bytes(info.total_size)
    );
    if let Some(comment) = &info.comment {
        if !comment.is_empty() {
            println!("Comment     {}", truncate(comment, 100));
        }
    }
    println!();
    println!("{:>12}  {:<10} {:<4} NAME", "SIZE", "METHOD", "FLAGS");
    for entry in &info.entries {
        let (method, flags) = if entry.is_dir {
            ("DIR".to_string(), String::new())
        } else {
            (
                entry.method.clone().unwrap_or_else(|| "?".into()),
                format!(
                    "{}{}{}",
                    if entry.supported { "" } else { "!" },
                    if entry.is_symlink { "L" } else { "" },
                    if entry.encrypted { "E" } else { "" }
                ),
            )
        };
        println!(
            "{:>12}  {:<10} {:<4} {}",
            if entry.is_dir {
                "-".to_string()
            } else {
                human_bytes(entry.size)
            },
            truncate(&method, 10),
            flags,
            entry.path
        );
    }
    let unsupported = info.unsupported();
    if !unsupported.is_empty() {
        println!();
        for entry in unsupported {
            println!(
                "! Unsupported: {}: {}",
                entry.path,
                entry
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| "unsupported feature".into())
            );
        }
    }
    if !info.warnings.is_empty() {
        println!();
        for warning in &info.warnings {
            println!("! {warning}");
        }
    }
}

fn print_test_report(report: &TestReport) {
    println!("{{ krat test }}");
    println!(
        "Archive     {} · {}",
        report.format.label(),
        if report.ok { "OK" } else { "FAILED" }
    );
    println!(
        "Verified    {} files · {} · {} ms",
        report.files_checked,
        human_bytes(report.bytes_verified),
        report.elapsed_ms
    );
    for failure in &report.failures {
        println!("! {failure}");
    }
}

fn run() -> i32 {
    let cli = Cli::parse();
    let password = cli.password.filter(|p| !p.is_empty());
    match cli.command {
        Command::Analyze(args) => {
            let progress = CliProgress::new(!cli.quiet && !cli.json);
            let options = AnalyzeOptions {
                sample_bytes: args.sample_mb.max(1) * 1024 * 1024,
                progress: progress.sink(),
                ..AnalyzeOptions::default()
            };
            let result = analyze_paths(&args.paths, &options);
            progress.finish_line();
            match result {
                Ok(report) => {
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        print_analyze(&report);
                    }
                    0
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    1
                }
            }
        }
        Command::List(args) => match list_archive(&args.archive, password) {
            Ok(info) => {
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&info).unwrap());
                } else {
                    print_archive_info(&info);
                }
                0
            }
            Err(err) => {
                eprintln!("error: {err}");
                1
            }
        },
        Command::Test(args) => {
            let progress = CliProgress::new(!cli.quiet && !cli.json);
            let result = test_archive(
                &args.archive,
                password,
                &progress.sink(),
                &CancelToken::new(),
            );
            progress.finish_line();
            match result {
                Ok(report) => {
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        print_test_report(&report);
                    }
                    if report.ok {
                        0
                    } else {
                        1
                    }
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    1
                }
            }
        }
        Command::Extract(args) => {
            let dest = args
                .output
                .unwrap_or_else(|| default_output_dir(&args.archive));
            let mut limits = SecurityLimits::default();
            if let Some(mb) = args.max_total_mb {
                limits.max_total_bytes = mb.max(1) * 1024 * 1024;
            }
            if let Some(ratio) = args.max_ratio {
                limits.max_compression_ratio = ratio;
            }
            limits.allow_symlinks = args.allow_symlinks;
            let options = ExtractOptions {
                dest: dest.clone(),
                selection: if args.select.is_empty() {
                    None
                } else {
                    Some(args.select.clone())
                },
                overwrite: !args.no_overwrite,
                limits,
            };
            let progress = CliProgress::new(!cli.quiet && !cli.json);
            let result = extract_archive(
                &args.archive,
                password,
                &options,
                &progress.sink(),
                &CancelToken::new(),
            );
            progress.finish_line();
            match result {
                Ok(report) => {
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        println!("{{ krat extract }}");
                        println!("Archive     {}", args.archive.display());
                        println!("Output      {}", dest.display());
                        println!(
                            "Extracted   {} files · {} folders · {} in {} ms",
                            report.files_extracted,
                            report.dirs_created,
                            human_bytes(report.bytes_written),
                            report.elapsed_ms
                        );
                        for warning in &report.warnings {
                            println!("! {warning}");
                        }
                    }
                    0
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    1
                }
            }
        }
        Command::Create(args) => {
            let inferred = Format::from_path(&args.output);
            let (format, preset) = match (args.preset, args.format, inferred) {
                (Some(preset_arg), None, _) => {
                    let preset = preset_arg.into_preset();
                    (preset.format(), preset)
                }
                (Some(preset_arg), Some(format_arg), _) => {
                    let preset = preset_arg.into_preset();
                    let format = format_arg.into_format();
                    if preset.format() != format {
                        eprintln!(
                            "error: --preset {} is a {} archive but --format {} was requested",
                            preset.id(),
                            preset.format().label(),
                            format.label()
                        );
                        return 1;
                    }
                    (format, preset)
                }
                (None, Some(format_arg), _) => {
                    let format = format_arg.into_format();
                    (format, Preset::from_format(format))
                }
                (None, None, Some(format)) => (format, Preset::from_format(format)),
                (None, None, None) => {
                    eprintln!(
                        "error: cannot infer an archive format from '{}'; pass --preset compatible|balanced|extreme|legacy-kgb or --format zip|7z|kgb|zpaq",
                        args.output.display()
                    );
                    return 1;
                }
            };
            if format == Format::Rar {
                eprintln!("error: creating .rar archives is intentionally not supported: the RAR compression algorithm is proprietary");
                return 1;
            }
            if let Some(level) = args.level {
                if level > 9 {
                    eprintln!("error: --level must be between 0 and 9");
                    return 1;
                }
            }
            let mut options = CreateOptions::new(args.sources, &args.output, format);
            options.preset = preset;
            options.level = args.level;
            options.password = password;
            let progress = CliProgress::new(!cli.quiet && !cli.json);
            let result = create_archive(&options, &progress.sink(), &CancelToken::new());
            progress.finish_line();
            match result {
                Ok(report) => {
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        println!("{{ krat create }}");
                        println!(
                            "Wrote       {} · {} · {} → {} ({:.1}%) in {} ms",
                            report.destination,
                            report.format.label(),
                            human_bytes(report.bytes_in),
                            human_bytes(report.bytes_out),
                            if report.bytes_in > 0 {
                                report.bytes_out as f64 / report.bytes_in as f64 * 100.0
                            } else {
                                0.0
                            },
                            report.elapsed_ms
                        );
                        println!(
                            "Contents    {} files · {} folders{}",
                            report.files,
                            report.dirs,
                            if options.password.is_some() {
                                " · encrypted"
                            } else {
                                ""
                            }
                        );
                        for warning in &report.warnings {
                            println!("! {warning}");
                        }
                    }
                    0
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    1
                }
            }
        }
    }
}

fn main() {
    std::process::exit(run());
}
