//! Medianas de apertura e indexación con datos sintéticos y SQLite en memoria.
//! Para incluir una portada, pasar la biblioteca PDFium y un PDF de prueba.
//!
//! ```text
//! cargo run --release -p nebula-core --example bench_library
//! cargo run --release -p nebula-core --features pdf --example bench_library -- <pdfium.dll> <libro.pdf>
//! ```
#![allow(clippy::print_stdout)] // Herramienta de consola.

use std::{
    fs::File,
    hint::black_box,
    io::{BufWriter, Write},
    time::Instant,
};

use nebula_core::{
    BookMetadata, ComicArchive, EpubBook, InsertOutcome, Library, LibraryQuery, NewBook, Timestamp,
};
use zip::write::SimpleFileOptions;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn bench<T>(label: &str, n: u32, mut f: impl FnMut() -> Result<T>) -> Result<()> {
    black_box(f()?);
    let mut samples = Vec::new();
    for _ in 0..11 {
        let start = Instant::now();
        for _ in 0..n {
            black_box(f()?);
        }
        samples.push(start.elapsed() / n);
    }
    samples.sort_unstable();
    println!("{label}: {:?}", samples[samples.len() / 2]);
    Ok(())
}

fn bench_archives() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cbz = dir.path().join("comic.cbz");
    let epub = dir.path().join("book.epub");
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(&epub)?));
    let opts = SimpleFileOptions::default();
    z.start_file("META-INF/container.xml", opts)?;
    write!(
        z,
        r#"<container><rootfiles><rootfile full-path="package.opf"/></rootfiles></container>"#
    )?;
    let mut opf = String::from("<package><manifest>");
    let mut spine = String::from("</manifest><spine>");
    for i in 0..2000 {
        opf.push_str(&format!(
            r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
        z.start_file(format!("c{i}.xhtml"), opts)?;
        write!(z, "<html><body>{i}</body></html>")?;
    }
    z.start_file("package.opf", opts)?;
    write!(z, "{opf}{spine}</spine></package>")?;
    z.finish()?.flush()?;
    // Solo se mide el índice del CBZ. No se decodifican las páginas.
    let mut z = zip::ZipWriter::new(BufWriter::new(File::create(&cbz)?));
    for i in 0..1000 {
        z.start_file(
            format!("page{i}.jpg"),
            opts.compression_method(zip::CompressionMethod::Stored),
        )?;
        z.write_all(&[1; 16384])?;
    }
    z.finish()?.flush()?;
    bench("Abrir CBZ de 1000 páginas", 3, || {
        Ok(ComicArchive::open(&cbz)?.page_count())
    })?;
    bench("Abrir EPUB de 2000 capítulos", 2, || {
        Ok(EpubBook::open(&epub)?.spine().len())
    })?;
    let book = EpubBook::open(&epub)?;
    bench("MIME de 2000 recursos", 3, || {
        for item in book.spine() {
            black_box(book.media_type(&item.href));
        }
        Ok(())
    })
}

fn bench_queries() -> Result<()> {
    let lib = Library::open_in_memory()?;
    let t = Timestamp::from_unix_seconds(1);
    let col = lib.create_collection("test", t)?;
    let mut ids = Vec::new();
    for i in 0..20000 {
        let book = NewBook::from_path(format!("Book {i}.epub"), 0)?.with_metadata(BookMetadata {
            author: Some(format!("author {}", i % 1000)),
            series: Some(format!("series {}", i % 1000)),
            ..Default::default()
        });
        if let InsertOutcome::Inserted(id) = lib.insert(&book, t)?
            && i % 1000 == 0
        {
            ids.push(id);
        }
    }
    lib.add_to_collection(col.id, &ids, t)?;
    for (name, q) in [
        (
            "author",
            LibraryQuery {
                author: Some("author 0".into()),
                ..Default::default()
            },
        ),
        (
            "series",
            LibraryQuery {
                series: Some("series 0".into()),
                ..Default::default()
            },
        ),
        (
            "collection",
            LibraryQuery {
                collection: Some(col.id),
                ..Default::default()
            },
        ),
    ] {
        assert_eq!(lib.list(&q)?.len(), 20);
        bench(name, 10, || Ok(lib.list(&q)?))?;
    }
    bench("Recuento por categoría", 10, || Ok(lib.stats()?))
}

fn main() -> Result<()> {
    bench_archives()?;
    bench_queries()?;
    #[cfg(feature = "pdf")]
    if let [dll, path] = std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        let engine = nebula_core::pdf::PdfEngine::load(std::path::Path::new(dll))?;
        bench("Portada PDF", 4, || {
            Ok(engine.cover(std::path::Path::new(path))?)
        })?;
    }
    Ok(())
}
