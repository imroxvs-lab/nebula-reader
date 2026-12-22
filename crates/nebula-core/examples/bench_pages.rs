//! Herramienta de desarrollo: mide la lectura de páginas de un cómic en el
//! orden en que las pide el lector.
//!
//! ```text
//! cargo run --release -p nebula-core --example bench_pages -- <cómic> [páginas=60]
//! ```
//! Recorre las primeras páginas en orden y, después, salta a la mitad y pide
//! también la anterior y las dos siguientes, como hace la precarga.
#![allow(clippy::print_stdout, clippy::print_stderr)] // Herramienta de consola.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use nebula_core::{ComicArchive, CoreResult};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("uso: bench_pages <cómic> [páginas=60]");
        return ExitCode::FAILURE;
    };
    let pages = args.next().and_then(|n| n.parse().ok()).unwrap_or(60);
    match run(Path::new(&path), pages) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &Path, pages: usize) -> CoreResult<()> {
    let start = Instant::now();
    let mut comic = ComicArchive::open(path)?;
    let opened = start.elapsed();
    let first = timed(&mut comic, 0)?;

    let count = comic.page_count().min(pages);
    let mut times = Vec::with_capacity(count);
    let start = Instant::now();
    for page in 1..count {
        times.push(timed(&mut comic, page)?);
    }
    let total = start.elapsed();
    times.sort_unstable();
    println!(
        "{}: abrir {opened:.1?}, primera {first:.1?}; {count} páginas en {total:.1?} \
         (mediana {:.1?}, máxima {:.1?})",
        path.display(),
        times.get(times.len() / 2).copied().unwrap_or_default(),
        times.last().copied().unwrap_or_default(),
    );

    // Salto a la mitad en un documento recién abierto.
    let middle = comic.page_count() / 2;
    let mut comic = ComicArchive::open(path)?;
    let jump = timed(&mut comic, middle)?;
    let start = Instant::now();
    for page in [middle.saturating_sub(1), middle + 1, middle + 2] {
        if page < comic.page_count() {
            timed(&mut comic, page)?;
        }
    }
    println!(
        "  salto a la página {middle}: {jump:.1?}; vecinas {:.1?}",
        start.elapsed()
    );
    Ok(())
}

fn timed(comic: &mut ComicArchive, page: usize) -> CoreResult<Duration> {
    let start = Instant::now();
    std::hint::black_box(comic.read_page(page)?.bytes.len());
    Ok(start.elapsed())
}
