//! Estado compartido de la aplicación.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use nebula_core::pdf::PdfEngine;
use nebula_core::{Book, BookId, CoreResult, Library, OpenDocument};
use tokio::sync::Semaphore;

use crate::documents::{DocumentCache, SharedDocument};
use crate::error::{CommandError, CommandResult};
use crate::pdf_queue::PdfQueue;

/// Documentos abiertos que se mantienen en memoria.
const OPEN_DOCUMENTS: usize = 3;
/// Portadas que se pueden generar a la vez. Decodificar una página grande usa
/// bastante CPU y memoria temporal; dos en paralelo es un buen equilibrio.
const PARALLEL_COVERS: usize = 2;

/// Estado gestionado por Tauri.
///
/// La biblioteca va en `Arc<Mutex<_>>` porque `rusqlite::Connection` no es
/// `Sync` y las operaciones se ejecutan en hilos bloqueantes
/// (`spawn_blocking`), que necesitan poseer una referencia `'static`.
#[derive(Debug, Clone)]
pub struct AppState {
    library: Arc<Mutex<Library>>,
    documents: Arc<DocumentCache>,
    thumbs_dir: Arc<PathBuf>,
    cover_permits: Arc<Semaphore>,
    /// Motor PDF; `None` si `pdfium.dll` no está disponible.
    pdf: Option<Arc<PdfEngine>>,
    /// Cola de PDFium para la lectura (páginas y texto); `None` sin motor PDF.
    pdf_queue: Option<Arc<PdfQueue>>,
}

impl AppState {
    /// Crea el estado con una biblioteca abierta y la carpeta de miniaturas.
    pub fn new(library: Library, thumbs_dir: PathBuf, pdf: Option<PdfEngine>) -> Self {
        let pdf = pdf.map(Arc::new);
        let pdf_queue = pdf.as_ref().and_then(|engine| {
            PdfQueue::start(Arc::clone(engine))
                .inspect_err(|error| {
                    tracing::warn!(%error, "no se pudo crear el hilo de PDF; PDF deshabilitado");
                })
                .ok()
                .map(Arc::new)
        });
        Self {
            library: Arc::new(Mutex::new(library)),
            documents: Arc::new(DocumentCache::new(OPEN_DOCUMENTS)),
            thumbs_dir: Arc::new(thumbs_dir),
            cover_permits: Arc::new(Semaphore::new(PARALLEL_COVERS)),
            pdf,
            pdf_queue,
        }
    }

    /// Motor PDF, o un error comprensible si no está disponible.
    pub fn pdf(&self) -> CommandResult<&PdfEngine> {
        self.pdf.as_deref().ok_or_else(no_pdf_engine)
    }

    /// Cola de PDFium para la lectura, o un error comprensible si no hay motor.
    pub fn pdf_queue(&self) -> CommandResult<&PdfQueue> {
        self.pdf_queue.as_deref().ok_or_else(no_pdf_engine)
    }

    /// Carpeta de la caché de miniaturas.
    pub fn thumbs_dir(&self) -> &Path {
        &self.thumbs_dir
    }

    /// Limitador de generación de portadas.
    pub fn cover_permits(&self) -> &Arc<Semaphore> {
        &self.cover_permits
    }

    /// Caché de documentos abiertos.
    pub fn documents(&self) -> &DocumentCache {
        &self.documents
    }

    /// Ejecuta `f` con la biblioteca bloqueada en un hilo de E/S, sin bloquear
    /// el runtime asíncrono ni el hilo de la interfaz.
    pub async fn with_library<T, F>(&self, f: F) -> CommandResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Library) -> CoreResult<T> + Send + 'static,
    {
        let state = self.clone();
        tauri::async_runtime::spawn_blocking(move || state.library_blocking(f)).await?
    }

    /// Ejecuta `f` con la biblioteca bloqueada. Solo desde hilos bloqueantes.
    pub fn library_blocking<T, F>(&self, f: F) -> CommandResult<T>
    where
        F: FnOnce(&Library) -> CoreResult<T>,
    {
        let guard = self
            .library
            .lock()
            .map_err(|_| CommandError::internal("la biblioteca quedó en un estado inválido"))?;
        f(&guard).map_err(CommandError::from)
    }

    /// Ejecuta `f` en un hilo bloqueante con una copia del estado.
    pub async fn blocking<T, F>(&self, f: F) -> CommandResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Self) -> CommandResult<T> + Send + 'static,
    {
        let state = self.clone();
        tauri::async_runtime::spawn_blocking(move || f(&state)).await?
    }

    /// Devuelve el documento abierto de un libro, abriéndolo si hace falta.
    /// Solo desde hilos bloqueantes.
    pub fn document(&self, id: BookId) -> CommandResult<(Book, SharedDocument)> {
        let book = self.library_blocking(|lib| lib.get(id))?;
        let document = self
            .documents
            .get_or_open(id, || OpenDocument::open(&book.path, book.format))?;
        Ok((book, document))
    }
}

fn no_pdf_engine() -> CommandError {
    CommandError::unsupported(
        "No se encontró el motor de PDF (pdfium.dll). Reinstala Nebula Reader para leer PDF.",
    )
}
