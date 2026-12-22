//! Estado compartido de la aplicación.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use nebula_core::pdf::PdfEngine;
use nebula_core::{BookId, CoreResult, Library, OpenDocument};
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
    pdf: Arc<LazyPdf>,
}

/// PDFium se carga la primera vez que hace falta: quien no abre PDF no paga su
/// memoria ni su tiempo de arranque.
#[derive(Debug)]
struct LazyPdf {
    /// Ruta de `pdfium.dll`; `None` si no se conoce la carpeta de recursos.
    library: Option<PathBuf>,
    /// `None` si el motor no está disponible.
    loaded: OnceLock<Option<Pdf>>,
}

/// Motor PDF y su cola para la lectura (páginas y texto).
#[derive(Debug)]
struct Pdf {
    engine: Arc<PdfEngine>,
    queue: PdfQueue,
}

impl LazyPdf {
    fn get(&self) -> CommandResult<&Pdf> {
        self.loaded
            .get_or_init(|| self.library.as_deref().and_then(load_pdf))
            .as_ref()
            .ok_or_else(|| {
                CommandError::unsupported(
                    "No se encontró el motor de PDF (pdfium.dll). Reinstala Nebula Reader para leer PDF.",
                )
            })
    }
}

/// Carga PDFium. Si falta, los PDF quedan deshabilitados pero la app funciona
/// con normalidad.
fn load_pdf(library: &Path) -> Option<Pdf> {
    let engine = PdfEngine::load(library)
        .inspect_err(|error| {
            tracing::warn!(path = %library.display(), %error, "motor PDF no disponible");
        })
        .ok()?;
    let engine = Arc::new(engine);
    let queue = PdfQueue::start(Arc::clone(&engine))
        .inspect_err(|error| {
            tracing::warn!(%error, "no se pudo crear el hilo de PDF; PDF deshabilitado");
        })
        .ok()?;
    tracing::info!(path = %library.display(), "motor PDF cargado");
    Some(Pdf { engine, queue })
}

impl AppState {
    /// Crea el estado con una biblioteca abierta, la carpeta de miniaturas y la
    /// ruta de `pdfium.dll`, que se cargará al usar el primer PDF.
    pub fn new(library: Library, thumbs_dir: PathBuf, pdfium: Option<PathBuf>) -> Self {
        Self {
            library: Arc::new(Mutex::new(library)),
            documents: Arc::new(DocumentCache::new(OPEN_DOCUMENTS)),
            thumbs_dir: Arc::new(thumbs_dir),
            cover_permits: Arc::new(Semaphore::new(PARALLEL_COVERS)),
            pdf: Arc::new(LazyPdf {
                library: pdfium,
                loaded: OnceLock::new(),
            }),
        }
    }

    /// Motor PDF, o un error comprensible si no está disponible.
    pub fn pdf(&self) -> CommandResult<&PdfEngine> {
        Ok(&self.pdf.get()?.engine)
    }

    /// Cola de PDFium para la lectura, o un error comprensible si no hay motor.
    pub fn pdf_queue(&self) -> CommandResult<&PdfQueue> {
        Ok(&self.pdf.get()?.queue)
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
    pub fn document(&self, id: BookId) -> CommandResult<SharedDocument> {
        // La biblioteca solo se consulta al abrir: así servir páginas no espera
        // si está ocupada (p. ej. con una importación).
        self.documents.get_or_open(id, || {
            let book = self.library_blocking(|lib| lib.get(id))?;
            Ok(OpenDocument::open(&book.path, book.format)?)
        })
    }
}
