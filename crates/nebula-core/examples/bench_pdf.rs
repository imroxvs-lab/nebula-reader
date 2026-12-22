//! Herramienta de desarrollo: mide el coste de mostrar páginas de un PDF.
//!
//! ```text
//! cargo run --release -p nebula-core --features pdf --example bench_pdf -- \
//!     <pdfium.dll> <archivo.pdf> [ancho=1536] [páginas…]
//! ```
//! Por cada página separa el render de PDFium, la codificación JPEG, la vista
//! previa de baja resolución y la extracción de texto. Al final repite render,
//! vista previa y texto con el archivo ya abierto, como hace la cola de la app.
//! Sin páginas indicadas mide la primera, la 150, la 300 y la última.
#![allow(clippy::print_stdout, clippy::print_stderr)] // Herramienta de consola.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use nebula_core::pdf::PdfEngine;

/// Ancho de la vista previa, igual que en la interfaz.
const PREVIEW_WIDTH: u32 = 384;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dll, pdf, rest @ ..] = args.as_slice() else {
        eprintln!("uso: bench_pdf <pdfium.dll> <archivo.pdf> [ancho] [páginas…]");
        return ExitCode::FAILURE;
    };
    let width = rest.first().and_then(|w| w.parse().ok()).unwrap_or(1536);
    let pages: Vec<u32> = rest.iter().skip(1).filter_map(|p| p.parse().ok()).collect();
    match run(&PathBuf::from(dll), &PathBuf::from(pdf), width, pages) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    dll: &Path,
    pdf: &Path,
    width: u32,
    pages: Vec<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let engine = PdfEngine::load(dll)?;
    println!("motor cargado en {:.1?}", start.elapsed());
    let start = Instant::now();
    let info = engine.info(pdf)?;
    println!(
        "{} páginas; apertura {:.1?}; ancho {width} px",
        info.page_count,
        start.elapsed()
    );
    // Lo que hace `book_open`: una apertura con páginas, metadatos e índice.
    let start = Instant::now();
    let summary = engine.summary(pdf)?;
    println!(
        "resumen al abrir {:.1?} (índice de {} entradas)",
        start.elapsed(),
        summary.outline.len()
    );
    let last = info.page_count - 1;
    let pages = if pages.is_empty() {
        let mut pages = vec![0, 150, 300, last];
        pages.retain(|p| *p <= last);
        pages.dedup();
        pages
    } else {
        pages
    };
    for &page in &pages {
        let start = Instant::now();
        let raw = engine.render_raw(pdf, page, width)?;
        let rendered = start.elapsed();
        let start = Instant::now();
        let jpeg = raw.to_jpeg()?;
        let encoded = start.elapsed();
        let start = Instant::now();
        engine.render(pdf, page, PREVIEW_WIDTH)?;
        let preview = start.elapsed();
        let start = Instant::now();
        let text = engine.text(pdf, page)?;
        let extracted = start.elapsed();
        println!(
            "p{page:>5}: render {rendered:>7.1?}  jpeg {encoded:>7.1?} ({:>4} KB)  \
             total {:>7.1?} | previa {preview:>6.1?} | texto {extracted:>6.1?} ({} fragmentos)",
            jpeg.jpeg.len() / 1024,
            rendered + encoded,
            text.spans.len()
        );
    }
    let file = engine.open_file(pdf)?;
    for page in pages {
        let start = Instant::now();
        file.render_raw(page, width)?;
        let rendered = start.elapsed();
        let start = Instant::now();
        file.render_raw(page, PREVIEW_WIDTH)?;
        let preview = start.elapsed();
        let start = Instant::now();
        file.text(page)?;
        println!(
            "p{page:>5}: archivo abierto: render {rendered:>7.1?} | previa sin JPEG {preview:>6.1?} | texto {:>6.1?}",
            start.elapsed()
        );
    }
    Ok(())
}
