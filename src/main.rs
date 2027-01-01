use reqwest::blocking::Client;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::{self, IsTerminal, Read, Write};
use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use crate::api::ImageResp;
use crossterm::terminal::size;
use crossterm::{
    cursor::{Hide, MoveTo, MoveToColumn, Show},
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use zeroize::Zeroize;

mod api;
use api::{fetch_endpoints, fetch_image, build_client, API};

const VERSION: &str = "0.1.7";

#[derive(Debug, Deserialize)]
struct ManyResp {
    results: Vec<ImageResp>,
}

#[derive(Default, Clone, Copy)]
struct DownloadFilters {
    min_size_kb: Option<f64>,
    min_width: Option<u32>,
    min_height: Option<u32>,
}

fn get_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 { return None; }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((w, h));
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let w = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let h = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return Some((w, h));
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12).is_some_and(|kind| kind == b"WEBP") {
        match bytes.get(12..16)? {
            b"VP8X" if bytes.len() >= 30 => {
                let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
                let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
                return Some((w, h));
            }
            b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] => {
                let w = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
                let h = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
                return Some((w as u32, h as u32));
            }
            b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
                let w = 1 + (((bytes[22] as u32 & 0x3f) << 8) | bytes[21] as u32);
                let h = 1 + (((bytes[24] as u32 & 0x0f) << 10)
                    | ((bytes[23] as u32) << 2)
                    | ((bytes[22] as u32 & 0xc0) >> 6));
                return Some((w, h));
            }
            _ => return None,
        }
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF { i += 1; continue; }
            let marker = bytes[i + 1];
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                let h = u16::from_be_bytes(bytes[i+5..i+7].try_into().ok()?) as u32;
                let w = u16::from_be_bytes(bytes[i+7..i+9].try_into().ok()?) as u32;
                return Some((w, h));
            }
            if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
                i += 2;
                continue;
            }
            if i + 4 > bytes.len() { return None; }
            i += 2 + u16::from_be_bytes(bytes[i+2..i+4].try_into().ok()?) as usize;
        }
    }
    None
}

fn looks_like_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12).is_some_and(|kind| kind == b"WEBP"))
        || bytes.starts_with(b"BM")
}

fn show_stats(client: &Client, categories: &[String]) {
    use std::time::Instant;

    const GREEN: &str = "\x1b[32m";
    const RED: &str = "\x1b[31m";
    const RESET: &str = "\x1b[0m";

    println!("Running Program Functional Test...");
    let start = Instant::now();

    if categories.is_empty() {
        println!("{RED}Program Test: Failed{RESET}");
        println!("No categories found from API.");
        return;
    }
    println!("Endpoints: {} categories found", categories.len());

    let category = &categories[0];

    let batch: ManyResp = match client.get(&format!("{}/{}", API, category))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json()) {
        Ok(i) => i,
        Err(_e) => {
            println!("{RED}Program Test: Failed{RESET}");
            println!("Failed to fetch image metadata for '{}'", category);
            return;
        }
    };
    let Some(img) = batch.results.first() else {
        println!("{RED}Program Test: Failed{RESET}");
        println!("The API returned no images for '{}'.", category);
        return;
    };
    println!("Single Image Fetch: {}Passed{}", GREEN, RESET);
    println!("Image URL: {}", img.url);

    let bytes = match client.get(&img.url).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
        Ok(b) => b,
        Err(_e) => {
            println!("{RED}Program Test: Failed{RESET}");
            println!("Failed to download image from '{}'", img.url);
            return;
        }
    };
    println!("Image Bytes: {}OK{}", GREEN, RESET);
    println!("Size: {:.2} KB", bytes.len() as f64 / 1024.0);

    let batch_resp: ManyResp = match client.get(&format!("{}/{}?amount=5", API, category))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json()) {
        Ok(b) => b,
        Err(_e) => {
            println!("{RED}Program Test: Failed{RESET}");
            println!("Failed to fetch batch URLs.");
            return;
        }
    };

    if batch_resp.results.len() < 2 {
        println!("{RED}Program Test: Failed{RESET}");
        println!("Batch download returned less than 2 images.");
        return;
    }
    println!("Batch Download ({} images): {}Passed{}", batch_resp.results.len(), GREEN, RESET);

    println!("Program Test: {}Passed{}", GREEN, RESET);
    println!("Time Taken: {:.2?}", start.elapsed());
}

fn check_all_endpoints(client: &Client, categories: &[String]) {
    if let Err(e) = client.get(API).send() {
        eprintln!("Warning: Initial connectivity check to {} failed: {}", API, e);
    }

    println!("Thorough Connectivity Check ({} categories):", categories.len());
    let start_time = Instant::now();
    const MAX_WORKERS: usize = 8;

    let (job_tx, job_rx) = mpsc::channel();
    for category in categories {
        let _ = job_tx.send(category.clone());
    }
    drop(job_tx);

    let job_rx = Arc::new(Mutex::new(job_rx));
    let (tx, rx) = mpsc::channel();
    let mut handles = Vec::new();

    for _ in 0..categories.len().min(MAX_WORKERS) {
        let job_rx = Arc::clone(&job_rx);
        let tx_clone = tx.clone();
        let thread_client = client.clone();

        handles.push(thread::spawn(move || {
            loop {
                let category = match job_rx.lock() {
                    Ok(receiver) => receiver.try_recv(),
                    Err(_) => break,
                };
                let Ok(category) = category else { break };

                let url = format!("{}/{}", API, category);
                let is_success = if let Ok(resp) = thread_client.get(&url).send() {
                    resp.status().is_success()
                } else {
                    false
                };
                let _ = tx_clone.send((category, is_success));
            }
        }));
    }
    drop(tx);

    let mut passed_count = 0;
    for _ in 0..categories.len() {
        if let Ok((category, is_success)) = rx.recv() {
            print!("  Checking {:<12} ... ", category);
            if is_success {
                println!("\x1b[32mPASSED\x1b[0m");
                passed_count += 1;
            } else {
                println!("\x1b[31mFAILED\x1b[0m");
            }
            let _ = io::stdout().flush();
        }
    }

    for handle in handles {
        let _ = handle.join();
    }
    println!("\nSummary: {}/{} endpoints are healthy. Time Taken: {:.2?}", passed_count, categories.len(), start_time.elapsed());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().collect();
    let mut upscale = true;
    if let Some(pos) = args.iter().position(|x| x == "--no-upscale") {
        upscale = false;
        args.remove(pos);
    }

    if matches!(args.get(1).map(String::as_str), Some("-h" | "--help")) {
        print_help();
        return Ok(());
    }
    if matches!(args.get(1).map(String::as_str), Some("-v" | "--version")) {
        println!("waifu-cli version {}", VERSION);
        return Ok(());
    }

    let client = build_client().unwrap_or_else(|e| { eprintln!("{}", e); std::process::exit(1); });

    let ep = fetch_endpoints(&client).map_err(|e| {
        format!("API Error: {}", e)
    })?;

    let mut categories = ep.sfw;
    categories.sort();

    if args.len() < 2 {
        let category = random_category(&categories)?;
        fetch_and_display_image(&client, category, upscale)?;
        return Ok(());
    }

    let command = &args[1];

    match command.as_str() {
        "-v" | "--version" => {
            println!("waifu-cli version {}", VERSION);
        }
        "-r" | "--random" => {
            let category = random_category(&categories)?;
            fetch_and_display_image(&client, category, upscale)?;
        }
        "-o" | "--open" => {
            let category = random_category(&categories)?;
            if let Ok(img) = fetch_image(&client, category) {
                println!("Opening random image: {}", img.url);
                let _ = if cfg!(target_os = "windows") {
                    Command::new("cmd").args(["/C", "start", &img.url]).spawn()
                } else if cfg!(target_os = "macos") {
                    Command::new("open").arg(&img.url).spawn()
                } else {
                    Command::new("xdg-open").arg(&img.url).spawn()
                };
            } else {
                eprintln!("Error: Failed to fetch image for opening.");
            }
        }
        "-l" | "--list" => {
            println!("Available categories:");
            for category in categories {
                println!("  {}", category);
            }
        }
        "-t" | "--test" => {
            show_stats(&client, &categories);
        }
        "--check-links" => {
            check_all_endpoints(&client, &categories);
        }
        "-c" | "--category" => {
            if args.len() < 3 {
                eprintln!("Error: The '-c' flag requires a category name.");
                eprintln!("Usage: waifu -c <category_name>");
                std::process::exit(1);
            }
            let category_name = &args[2];
            if categories.contains(category_name) {
                if args.len() >= 5 && (args[3] == "-n" || args[3] == "--batch") {
                    let amount_str = &args[4];
                    match amount_str.parse::<usize>() {
                        Ok(amount) => {
                            let mut filters = DownloadFilters::default();
                            let mut i = 5;
                            while i < args.len() {
                                match args[i].as_str() {
                                    "--min-size" => {
                                        if let Some(s) = args.get(i+1).and_then(|v| v.parse().ok()) { filters.min_size_kb = Some(s); }
                                        i += 2;
                                    }
                                    "--min-width" => {
                                        if let Some(w) = args.get(i+1).and_then(|v| v.parse().ok()) { filters.min_width = Some(w); }
                                        i += 2;
                                    }
                                    "--min-height" => {
                                        if let Some(h) = args.get(i+1).and_then(|v| v.parse().ok()) { filters.min_height = Some(h); }
                                        i += 2;
                                    }
                                    _ => i += 1,
                                }
                            }
                            batch_download(&client, category_name, amount, filters)?
                        },
                        Err(_e) => {
                            eprintln!("Error: Invalid amount '{}'.", amount_str);
                            std::process::exit(1);
                        }
                    }
                } else {
                    fetch_and_display_image(&client, category_name, upscale)?;
                }
            } else {
                eprintln!("Error: Invalid category '{}'.", category_name);
                eprintln!("Run 'waifu -l' to see available categories.");
                std::process::exit(1);
            }
        }
        "-h" | "--help" => {
            print_help();
        }
        _ => {
            eprintln!("Error: Unknown command '{}'.", command);
            eprintln!("Run 'waifu --help' for a list of available commands.");
            std::process::exit(1);
        }
    }
    Ok(())
}

fn print_help() {
    println!("Usage: waifu <command>");
    println!("\nA simple CLI to fetch images from nekos.best.\n");
    println!("Commands:");
    println!("  -c, --category <name>   Fetch an image from a specific category");
    println!("  -n, --batch <amount>    Use '-n <amount>' after category to batch download (e.g. -c waifu -n 50)");
    println!("  -l, --list              List all available categories");
    println!("  -r, --random            Fetch a random image from a random category");
    println!("  -v, --version           Show version information");
    println!("  -o                      Open the image URL in the default system viewer");
    println!("  -t, --test              Test connectivity");
    println!("  --min-size <KB>         Filter batch downloads by minimum file size");
    println!("  --min-width <pixels>    Filter batch downloads by minimum width");
    println!("  --min-height <pixels>   Filter batch downloads by minimum height");
    println!("  --no-upscale            Don't upscale small images to fit the terminal");
    println!("  --check-links           Perform a deep check of category endpoints");
    println!("  -h, --help              Show this help message");
}

fn random_category(categories: &[String]) -> Result<&str, io::Error> {
    if categories.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The API returned no available categories.",
        ));
    }
    let index = rand::random::<usize>() % categories.len();
    Ok(&categories[index])
}

fn save_bytes_unique(url: &str, bytes: &[u8]) -> io::Result<String> {
    let path_part = url.split(['?', '#']).next().unwrap_or_default();
    let basename = path_part.rsplit('/').next().unwrap_or_default();
    let basename = if basename.is_empty() || basename == "." || basename == ".." {
        "waifu.png"
    } else {
        basename
    };
    let path = Path::new(basename);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("waifu");
    let extension = path.extension().and_then(|s| s.to_str());

    for suffix in 0u64.. {
        let filename = if suffix == 0 {
            basename.to_owned()
        } else if let Some(extension) = extension {
            format!("{}-{}.{}", stem, suffix, extension)
        } else {
            format!("{}-{}", stem, suffix)
        };
        match OpenOptions::new().write(true).create_new(true).open(&filename) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&filename);
                    return Err(error);
                }
                return Ok(filename);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("infinite filename suffix range")
}

fn run_viewer(
    child: &mut Child,
    bytes: &[u8],
    timeout: Duration,
    termination_requested: Option<&AtomicBool>,
) -> Option<ExitStatus> {
    let stdin = child.stdin.take()?;
    thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut stdin = stdin;
            stdin.write_all(bytes)
        });
        let deadline = Instant::now() + timeout;
        let status = loop {
            if termination_requested.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let input_written = writer.join().is_ok_and(|result| result.is_ok());
        status.filter(|_| input_written)
    })
}

fn render_image(
    bytes: &[u8],
    cols: u16,
    rows: u16,
    is_interactive: bool,
    upscale: bool,
    termination_requested: Option<&AtomicBool>,
) -> bool {
    let title = "--waifu-cli--";
    let title_padding = cols.saturating_sub(title.len() as u16) / 2;
    let _ = execute!(io::stdout(), MoveToColumn(title_padding));
    println!("{}", title);
    println!();

    let h_val = rows.saturating_sub(3).to_string();
    let w_val = cols.to_string();
    let place_val = format!("{}x{}@0x1", w_val, h_val);
    let chafa_size = format!("{}x{}", w_val, h_val);

    let mut kitty_args = vec!["+kitten", "icat", "--stdin", "yes"];
    if upscale {
        kitty_args.push("--scale-up");
    }
    if is_interactive {
        kitty_args.push("--place");
        kitty_args.push(&place_val);
    }

    let viewers: [(&str, Vec<&str>); 4] = [
        ("kitty", kitty_args.clone()),
        ("wezterm", vec!["imgcat", "--width", &w_val, "--height", &h_val]),
        ("viu", vec!["-w", &w_val, "-h", &h_val, "-"]),
        ("chafa", vec!["--size", &chafa_size, "-"]),
    ];

    for (cmd, args) in viewers {
        let mut command = Command::new(cmd);
        command.args(&args).stdin(Stdio::piped()).stdout(Stdio::inherit());

        if cmd != "kitty" && is_interactive {
            let _ = execute!(io::stdout(), MoveTo(0, 2));
        }
        if termination_requested.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return false;
        }
        if let Ok(mut child) = command.spawn() {
            if run_viewer(&mut child, bytes, Duration::from_secs(15), termination_requested)
                .is_some_and(|status| status.success())
            {
                return true;
            }
            if is_interactive {
                let _ = execute!(io::stdout(), terminal::Clear(terminal::ClearType::All), MoveTo(0, 0));
                let _ = execute!(io::stdout(), MoveToColumn(title_padding));
                println!("{}\n", title);
            }
        } else if cmd != "kitty" && is_interactive {
            let _ = execute!(io::stdout(), terminal::Clear(terminal::ClearType::All), MoveTo(0, 0));
            let _ = execute!(io::stdout(), MoveToColumn(title_padding));
            println!("{}\n", title);
        }
    }
    false
}

struct TerminalGuard {
    alternate_screen: bool,
    raw_mode: bool,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        execute!(io::stdout(), EnterAlternateScreen)?;
        let guard = Self { alternate_screen: true, raw_mode: false };
        execute!(io::stdout(), Hide)?;
        Ok(guard)
    }

    fn enable_raw_mode(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        self.raw_mode = true;
        Ok(())
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        if self.raw_mode {
            terminal::disable_raw_mode()?;
            self.raw_mode = false;
        }
        Ok(())
    }

    fn restore(&mut self) {
        if self.raw_mode {
            if terminal::disable_raw_mode().is_ok() {
                self.raw_mode = false;
            }
        }
        if self.alternate_screen {
            if execute!(io::stdout(), LeaveAlternateScreen, Show).is_ok() {
                self.alternate_screen = false;
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

enum ImageLoadMessage {
    Downloading { downloaded: u64, total: Option<u64> },
    Finished(Result<(ImageResp, Vec<u8>), String>),
}

fn render_loading_screen(message: &str, frame: usize, previous_size: &mut Option<(u16, u16)>) {
    let (cols, rows) = size().unwrap_or((80, 24));
    let mut stdout = io::stdout();
    if *previous_size != Some((cols, rows)) {
        let _ = execute!(&mut stdout, terminal::Clear(terminal::ClearType::All));
        let title = "--waifu-cli--";
        let title_x = cols.saturating_sub(title.len() as u16) / 2;
        let title_y = rows.min(2).saturating_sub(1);
        let _ = execute!(&mut stdout, MoveTo(title_x, title_y));
        let _ = write!(&mut stdout, "{}", title);
        *previous_size = Some((cols, rows));
    }

    const SPINNER: [char; 4] = ['|', '/', '-', '\\'];
    let status = format!("{} {}", SPINNER[frame % SPINNER.len()], message);
    let x = cols.saturating_sub(status.len() as u16) / 2;
    let y = rows / 2;
    let _ = execute!(
        &mut stdout,
        MoveTo(x, y),
        terminal::Clear(terminal::ClearType::CurrentLine)
    );
    let _ = write!(&mut stdout, "{}", status);
    let _ = stdout.flush();
}

fn load_image_with_progress(
    client: &Client,
    category: &str,
    termination_requested: &AtomicBool,
) -> Result<(ImageResp, Vec<u8>), String> {
    let (tx, rx) = mpsc::channel();
    let thread_client = client.clone();
    let category = category.to_owned();
    let handle = thread::spawn(move || {
        let result = match fetch_image(&thread_client, &category) {
            Ok(img) => {
                thread_client
                    .get(&img.url)
                    .send()
                    .and_then(|response| response.error_for_status())
                    .map_err(|error| format!("Failed to download image: {}", error))
                    .and_then(|mut response| {
                        let total = response.content_length();
                        let mut downloaded = 0u64;
                        let mut bytes = Vec::new();
                        let mut buffer = [0u8; 16 * 1024];
                        let mut last_update = Instant::now();
                        let _ = tx.send(ImageLoadMessage::Downloading { downloaded, total });
                        loop {
                            let read = response
                                .read(&mut buffer)
                                .map_err(|error| format!("Failed to read image: {}", error))?;
                            if read == 0 {
                                break;
                            }
                            bytes.extend_from_slice(&buffer[..read]);
                            downloaded = downloaded.saturating_add(read as u64);
                            if last_update.elapsed() >= Duration::from_millis(100)
                                || total.is_some_and(|total| downloaded >= total)
                            {
                                let _ = tx.send(ImageLoadMessage::Downloading { downloaded, total });
                                last_update = Instant::now();
                            }
                        }
                        if bytes.is_empty() || !looks_like_image(&bytes) {
                            return Err("The URL didn't return a supported image file.".to_owned());
                        }
                        Ok((img, bytes))
                    })
            }
            Err(error) => Err(error),
        };
        let _ = tx.send(ImageLoadMessage::Finished(result));
    });

    let mut message = "Fetching image details (q to cancel)".to_owned();
    let mut frame = 0usize;
    let mut previous_size = None;
    loop {
        if termination_requested.load(Ordering::Relaxed) {
            return Err("Termination requested.".to_owned());
        }
        render_loading_screen(&message, frame, &mut previous_size);
        if event::poll(Duration::from_millis(100)).map_err(|error| error.to_string())? {
            if let Event::Key(key) = event::read().map_err(|error| error.to_string())? {
                let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('c' | 'C'));
                if ctrl_c {
                    termination_requested.store(true, Ordering::Relaxed);
                    return Err("Termination requested.".to_owned());
                }
                if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    return Err("Loading cancelled by user.".to_owned());
                }
            }
        }
        match rx.try_recv() {
            Ok(ImageLoadMessage::Downloading { downloaded, total }) => {
                message = match total.filter(|total| *total > 0) {
                    Some(total) => format!(
                        "Downloading image {}% (q to cancel)",
                        downloaded.saturating_mul(100).checked_div(total).unwrap_or(0).min(100)
                    ),
                    None => format!(
                        "Downloading image ({:.1} MiB, q to cancel)",
                        downloaded as f64 / (1024.0 * 1024.0)
                    ),
                };
                frame = frame.wrapping_add(1);
            }
            Ok(ImageLoadMessage::Finished(result)) => {
                let _ = handle.join();
                return result;
            }
            Err(mpsc::TryRecvError::Empty) => frame = frame.wrapping_add(1),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err("Image loading stopped unexpectedly.".to_owned());
            }
        }
    }
}

fn fetch_and_display_image(client: &Client, category: &str, upscale: bool) -> Result<(), Box<dyn std::error::Error>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "Interactive image mode needs a terminal.",
        ).into());
    }
    let termination_requested = Arc::new(AtomicBool::new(false));
    let _sigint_registration = signal_hook::flag::register(
        signal_hook::consts::SIGINT,
        Arc::clone(&termination_requested),
    )?;
    let _sigterm_registration = signal_hook::flag::register(
        signal_hook::consts::SIGTERM,
        Arc::clone(&termination_requested),
    )?;
    let mut terminal_guard = TerminalGuard::enter()?;
    terminal_guard.enable_raw_mode()?;
    let mut last_bytes: Vec<u8> = Vec::new();
    let mut load_error = None;

    loop {
        let (img, mut bytes) = match load_image_with_progress(client, category, &termination_requested) {
            Ok(image) => image,
            Err(error) => {
                load_error = Some(error);
                break;
            }
        };
        let _ = execute!(io::stdout(), terminal::Clear(terminal::ClearType::All), MoveTo(0, 0));

        let (cols, rows) = size().unwrap_or((80, 24));
        if !render_image(&bytes, cols, rows, true, upscale, Some(&termination_requested)) {
            println!("No terminal image viewer found (kitty, wezterm, viu, chafa).");
            println!("Image URL: {}", img.url);
        }

        let mut continue_fetching = false;

        'input: loop {
            if termination_requested.load(Ordering::Relaxed) {
                break 'input;
            }
            let print_prompt = || -> io::Result<()> {
                let prompt = "[s]ave | [u]rl | [a]rtist | [o]pen | [n]ext | [q]uit:";
                let (c, r) = size().unwrap_or((80, 24));
                let p_padding = c.saturating_sub(prompt.len() as u16) / 2;
                execute!(
                    io::stdout(),
                    MoveTo(p_padding, r.saturating_sub(1)),
                    terminal::Clear(terminal::ClearType::CurrentLine)
                )?;
                print!("{}", prompt);
                io::stdout().flush()
            };
            let _ = print_prompt();

            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            match event::read()? {
                Event::Key(key_event) => {
                    if key_event.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key_event.code, KeyCode::Char('c' | 'C'))
                    {
                        termination_requested.store(true, Ordering::Relaxed);
                        break 'input;
                    }
                    match key_event.code {
                    KeyCode::Char('s') => {
                        terminal_guard.disable_raw_mode()?;
                        let _ = execute!(io::stdout(), MoveToColumn(0), terminal::Clear(terminal::ClearType::CurrentLine));
                        if let Ok(filename) = save_bytes_unique(&img.url, &bytes) {
                            println!("Image saved as {}", filename);
                            println!();
                        } else {
                            eprintln!("Error: Failed to save image.");
                        }
                        terminal_guard.enable_raw_mode()?;
                    }
                    KeyCode::Char('u') => {
                        terminal_guard.disable_raw_mode()?;
                        let _ = execute!(io::stdout(), MoveToColumn(0), terminal::Clear(terminal::ClearType::CurrentLine));
                        println!("\nImage URL: {}", img.url);
                        terminal_guard.enable_raw_mode()?;
                        let _ = print_prompt();
                    }
                    KeyCode::Char('a') => {
                        terminal_guard.disable_raw_mode()?;
                        let _ = execute!(io::stdout(), MoveToColumn(0), terminal::Clear(terminal::ClearType::CurrentLine));
                        println!("--- Metadata ---");
                        println!("Artist: {}", img.artist_name.as_deref().unwrap_or("Unknown"));
                        if let Some(ref href) = img.artist_href { println!("Artist Link: {}", href); }
                        if let Some(ref src) = img.source_url { println!("Source: {}", src); }
                        println!("----------------");
                        println!("(Press any key to return)");
                        let _ = event::read();
                        terminal_guard.enable_raw_mode()?;
                        let _ = execute!(io::stdout(), terminal::Clear(terminal::ClearType::FromCursorUp));
                        let _ = print_prompt();
                    }
                    KeyCode::Char('o') => {
                        let _ = if cfg!(target_os = "windows") {
                            Command::new("cmd").args(["/C", "start", &img.url]).spawn()
                        } else if cfg!(target_os = "macos") {
                            Command::new("open").arg(&img.url).spawn()
                        } else {
                            Command::new("xdg-open").arg(&img.url).spawn()
                        };
                    }
                    KeyCode::Char('n') => {
                        continue_fetching = true;
                        break 'input;
                    }
                    KeyCode::Enter | KeyCode::Char('q') => break 'input,
                    _ => {}
                    }
                }
                Event::Resize(new_cols, new_rows) => {
                    let _ = execute!(io::stdout(), terminal::Clear(terminal::ClearType::All), MoveTo(0, 0));
                    if !render_image(&bytes, new_cols, new_rows, true, upscale, Some(&termination_requested)) {
                        println!("No terminal image viewer found (kitty, wezterm, viu, chafa).");
                        println!("Image URL: {}", img.url);
                    }
                }
                _ => {}
            }
        }

        println!();
        last_bytes = bytes.clone();
        if !continue_fetching {
            break;
        }
        bytes.zeroize();
    }

    terminal_guard.restore();
    if termination_requested.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "Image viewer interrupted.").into());
    }
    if let Some(error) = load_error {
        eprintln!("Error: {}", error);
    }
    if !last_bytes.is_empty() {
        let (cols, rows) = size().unwrap_or((80, 24));
        render_image(&last_bytes, cols, rows, false, upscale, None);
        last_bytes.zeroize();
    }
    Ok(())
}

enum DownloadOutcome {
    Saved,
    RejectedByFilter,
    Failed(String),
}

fn batch_download(client: &Client, category: &str, count: usize, filters: DownloadFilters) -> Result<(), Box<dyn std::error::Error>> {
    if count == 0 {
        return Err("Batch amount must be greater than zero.".into());
    }
    println!("Starting batch download of {} images from category '{}'...", count, category);
    let start_time = Instant::now();
    let mut seen_urls = HashSet::new();
    let mut saved = 0usize;
    let mut attempted = 0usize;
    let mut rejected = 0usize;
    let mut failed = 0usize;
    let mut stalled_batches = 0usize;
    const MAX_STALLED_BATCHES: usize = 3;

    while saved < count {
        let request_amount = (count - saved).min(20);
        let mut data: ManyResp = client
            .get(format!("{}/{}?amount={}", API, category, request_amount))
            .send()?
            .error_for_status()?
            .json()?;
        if data.results.is_empty() {
            break;
        }

        data.results.retain(|img| seen_urls.insert(img.url.clone()));
        let mut urls: Vec<String> = data.results.into_iter().map(|img| img.url).collect();
        if urls.is_empty() {
            stalled_batches += 1;
            if stalled_batches >= MAX_STALLED_BATCHES {
                eprintln!("API returned no new image URLs in {} consecutive batches.", stalled_batches);
                break;
            }
            continue;
        }
        stalled_batches = 0;
        urls.truncate(count - saved);
        let queued = urls.len();

        let workers = urls.len().min(32);
        let (job_tx, job_rx) = mpsc::channel::<String>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (res_tx, res_rx) = mpsc::channel::<DownloadOutcome>();
        for url in urls {
            let _ = job_tx.send(url);
        }
        drop(job_tx);

        let mut handles = Vec::new();
        for _ in 0..workers {
            let job_rx = Arc::clone(&job_rx);
            let res_tx = res_tx.clone();
            let thread_client = client.clone();
            handles.push(thread::spawn(move || loop {
                let url = match job_rx.lock() {
                    Ok(receiver) => match receiver.recv() {
                        Ok(url) => url,
                        Err(_) => break,
                    },
                    Err(_) => break,
                };

                let mut outcome = DownloadOutcome::Failed("download failed".to_owned());
                for attempt in 0..3 {
                    match thread_client.get(&url).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
                        Ok(bytes) => {
                            if !looks_like_image(&bytes) {
                                outcome = DownloadOutcome::Failed("response was not a supported image file".to_owned());
                                break;
                            }
                            let size_kb = bytes.len() as f64 / 1024.0;
                            let dims = get_image_dimensions(&bytes);
                            let size_ok = filters.min_size_kb.map_or(true, |minimum| size_kb >= minimum);
                            let width_ok = filters.min_width.map_or(true, |minimum| dims.is_some_and(|(width, _)| width >= minimum));
                            let height_ok = filters.min_height.map_or(true, |minimum| dims.is_some_and(|(_, height)| height >= minimum));
                            if !size_ok || !width_ok || !height_ok {
                                outcome = DownloadOutcome::RejectedByFilter;
                            } else {
                                outcome = match save_bytes_unique(&url, &bytes) {
                                    Ok(_) => DownloadOutcome::Saved,
                                    Err(error) => DownloadOutcome::Failed(format!("save failed: {}", error)),
                                };
                            }
                            break;
                        }
                        Err(error) => {
                            outcome = DownloadOutcome::Failed(error.to_string());
                            if attempt < 2 {
                                thread::sleep(std::time::Duration::from_millis(500));
                            }
                        }
                    }
                }
                let _ = res_tx.send(outcome);
            }));
        }
        drop(res_tx);

        let mut received = 0usize;
        while received < queued {
            match res_rx.recv() {
                Ok(DownloadOutcome::Saved) => saved += 1,
                Ok(DownloadOutcome::RejectedByFilter) => rejected += 1,
                Ok(DownloadOutcome::Failed(error)) => {
                    failed += 1;
                    eprintln!("\nBatch item failed: {}", error);
                }
                Err(_) => break,
            }
            received += 1;
            attempted += 1;
            print!("\rProcessed {} candidates; saved {}/{}", attempted, saved, count);
            let _ = io::stdout().flush();
        }
        for handle in handles {
            let _ = handle.join();
        }
    }

    println!("\nSaved {}/{} requested images in {:.2?} ({} candidates, {} filtered, {} failed).", saved, count, start_time.elapsed(), attempted, rejected, failed);
    if saved < count {
        eprintln!("The API didn't provide enough unique usable images to meet the requested amount.");
    }
    Ok(())
}
