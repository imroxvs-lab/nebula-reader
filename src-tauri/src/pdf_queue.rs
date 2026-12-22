//! Cola de trabajos de PDFium con prioridad.
//!
//! PDFium atiende las llamadas de una en una (feature `thread_safe` de
//! `pdfium-render`). Si cada petición del protocolo llamara a PDFium desde su
//! propio hilo, el orden lo decidiría quién gana el bloqueo: al saltar de la
//! página 1 a la 300, la 300 esperaba detrás de las páginas intermedias y de sus
//! precargas. Aquí un único hilo dueño de los turnos elige siempre el trabajo
//! más útil:
//!
//! 1. primero los renders, más cerca de la página que mira el usuario
//!    («foco», que la interfaz comunica con [`PdfQueue::focus`]);
//! 2. a igual distancia, el más barato (la vista previa antes que la página
//!    nítida) y luego el más reciente;
//! 3. el texto de las páginas, al final: no se ve, solo se selecciona.
//!
//! Los trabajos pedidos antes del último cambio de foco que quedan lejos de él
//! se descartan sin llamar a PDFium: son páginas que el usuario ya pasó.
//!
//! Los trabajos seguidos del mismo libro comparten el archivo abierto: mostrar
//! una página son varios (vista previa, página nítida, texto y precarga).
//!
//! La codificación JPEG no está aquí: no usa PDFium y se hace en paralelo en
//! el hilo de la petición.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use nebula_core::BookId;
use nebula_core::pdf::{PageText, PdfEngine, PdfFile, RawPage};
use tokio::sync::oneshot;

use crate::error::{CommandError, CommandResult};

/// Distancia (en páginas) al foco a partir de la cual un trabajo pedido antes
/// del último cambio de foco se considera obsoleto. Cubre la precarga (hasta 4
/// por delante en doble página) y las páginas montadas en modo vertical.
const STALE_DISTANCE: u32 = 8;
/// Trabajos que se atienden sin reabrir el archivo. PDFium conserva los datos
/// de cada página que lee mientras el documento sigue abierto (medido: 1,3 MB
/// por página en un PDF escaneado); reabrirlo de vez en cuando acota esa memoria.
const JOBS_PER_OPEN: u32 = 16;
/// Tiempo sin trabajo tras el que se cierra el archivo.
const IDLE_CLOSE: Duration = Duration::from_secs(2);

/// Trabajo pedido a PDFium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Render a `width` píxeles de ancho.
    Render { width: u32 },
    /// Texto con posiciones.
    Text,
}

impl Work {
    /// Coste relativo para desempatar: renders por ancho creciente, texto al final.
    fn rank(self) -> (bool, u32) {
        match self {
            Self::Render { width } => (false, width),
            Self::Text => (true, 0),
        }
    }
}

/// Resultado de un trabajo.
#[derive(Debug)]
enum Output {
    Page(RawPage),
    Text(PageText),
}

/// `None` si el trabajo se descartó por obsoleto.
type Reply = nebula_core::CoreResult<Option<Output>>;

#[derive(Debug)]
struct Request {
    path: PathBuf,
    reply: oneshot::Sender<Reply>,
}

#[derive(Debug)]
enum Message {
    Focus { book: BookId, page: u32 },
    Work(Job<Request>),
}

/// Trabajo pendiente con los datos que deciden su prioridad.
#[derive(Debug)]
struct Job<T> {
    book: BookId,
    page: u32,
    work: Work,
    payload: T,
}

/// Cola de PDFium. Al soltarse se cierra el canal y el hilo termina cuando
/// acaba el trabajo en curso.
#[derive(Debug)]
pub struct PdfQueue {
    sender: mpsc::Sender<Message>,
}

impl PdfQueue {
    /// Arranca el hilo de PDFium.
    ///
    /// # Errors
    /// Si el sistema no permite crear el hilo.
    pub fn start(engine: Arc<PdfEngine>) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("pdfium".to_owned())
            .spawn(move || run(&engine, &receiver))?;
        Ok(Self { sender })
    }

    /// Indica qué página está mirando el usuario en un libro.
    pub fn focus(&self, book: BookId, page: u32) {
        // Solo falla si el hilo terminó; entonces no hay nada que priorizar.
        let _ = self.sender.send(Message::Focus { book, page });
    }

    /// Renderiza una página. `None` si se descartó por obsoleta.
    pub async fn render(
        &self,
        book: BookId,
        path: PathBuf,
        page: u32,
        width: u32,
    ) -> CommandResult<Option<RawPage>> {
        match self
            .submit(book, path, page, Work::Render { width })
            .await?
        {
            Some(Output::Page(raw)) => Ok(Some(raw)),
            Some(Output::Text(_)) => Err(CommandError::internal("respuesta de PDFium inesperada")),
            None => Ok(None),
        }
    }

    /// Texto de una página. `None` si se descartó por obsoleta.
    pub async fn text(
        &self,
        book: BookId,
        path: PathBuf,
        page: u32,
    ) -> CommandResult<Option<PageText>> {
        match self.submit(book, path, page, Work::Text).await? {
            Some(Output::Text(text)) => Ok(Some(text)),
            Some(Output::Page(_)) => Err(CommandError::internal("respuesta de PDFium inesperada")),
            None => Ok(None),
        }
    }

    async fn submit(
        &self,
        book: BookId,
        path: PathBuf,
        page: u32,
        work: Work,
    ) -> CommandResult<Option<Output>> {
        let (reply, response) = oneshot::channel();
        let closed = || CommandError::internal("el motor de PDF se ha detenido");
        self.sender
            .send(Message::Work(Job {
                book,
                page,
                work,
                payload: Request { path, reply },
            }))
            .map_err(|_| closed())?;
        Ok(response.await.map_err(|_| closed())??)
    }
}

/// Archivo abierto y trabajos atendidos con él.
struct OpenFile<'a> {
    file: PdfFile<'a>,
    jobs: u32,
}

/// Archivo para el siguiente trabajo: el que ya está abierto, si es el mismo
/// libro y no ha agotado sus trabajos, o recién abierto.
fn file_for<'a, 'e>(
    engine: &'e PdfEngine,
    current: &'a mut Option<OpenFile<'e>>,
    path: &Path,
) -> nebula_core::CoreResult<&'a PdfFile<'e>> {
    if current
        .as_ref()
        .is_some_and(|open| open.jobs >= JOBS_PER_OPEN || open.file.path() != path)
    {
        // Se cierra antes de abrir el nuevo para no tener los dos en memoria.
        *current = None;
    }
    let open = match current {
        Some(open) => open,
        empty => empty.insert(OpenFile {
            file: engine.open_file(path)?,
            jobs: 0,
        }),
    };
    open.jobs += 1;
    Ok(&open.file)
}

/// Bucle del hilo de PDFium.
fn run(engine: &PdfEngine, receiver: &mpsc::Receiver<Message>) {
    let mut scheduler = Scheduler::default();
    let mut current = None;
    loop {
        if scheduler.is_empty() {
            let message = if current.is_some() {
                receiver.recv_timeout(IDLE_CLOSE)
            } else {
                receiver.recv().map_err(RecvTimeoutError::from)
            };
            match message {
                Ok(message) => accept(&mut scheduler, message),
                Err(RecvTimeoutError::Timeout) => {
                    current = None;
                    continue;
                }
                // Todos los emisores se soltaron: la app se cierra.
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        // Se recoge todo lo que haya llegado para decidir con la cola completa.
        while let Ok(message) = receiver.try_recv() {
            accept(&mut scheduler, message);
        }
        for job in scheduler.take_stale() {
            let _ = job.payload.reply.send(Ok(None));
        }
        let Some(job) = scheduler.pop() else { continue };
        // Quien pidió el trabajo ya no espera la respuesta.
        if job.payload.reply.is_closed() {
            continue;
        }
        let Request { path, reply } = job.payload;
        let result = file_for(engine, &mut current, &path).and_then(|file| match job.work {
            Work::Render { width } => file.render_raw(job.page, width).map(Output::Page),
            Work::Text => file.text(job.page).map(Output::Text),
        });
        if result.is_err() {
            // El archivo pudo cambiar o desaparecer: el siguiente trabajo lo reabre.
            current = None;
        }
        let _ = reply.send(result.map(Some));
    }
}

fn accept(scheduler: &mut Scheduler<Request>, message: Message) {
    match message {
        Message::Focus { book, page } => scheduler.focus(book, page),
        Message::Work(job) => scheduler.push(job),
    }
}

/// Política de la cola, separada del hilo y de PDFium para poder probarla.
#[derive(Debug)]
struct Scheduler<T> {
    /// Trabajos pendientes con su número de llegada.
    pending: Vec<(u64, Job<T>)>,
    /// Página enfocada de cada libro y número de llegada del aviso.
    focus: HashMap<BookId, (u32, u64)>,
    next: u64,
}

impl<T> Default for Scheduler<T> {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            focus: HashMap::new(),
            next: 0,
        }
    }
}

impl<T> Scheduler<T> {
    fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    fn sequence(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn focus(&mut self, book: BookId, page: u32) {
        let sequence = self.sequence();
        self.focus.insert(book, (page, sequence));
    }

    fn push(&mut self, job: Job<T>) {
        let sequence = self.sequence();
        self.pending.push((sequence, job));
    }

    /// Distancia al foco de su libro (0 si el libro no tiene foco).
    fn distance(&self, job: &Job<T>) -> u32 {
        self.focus
            .get(&job.book)
            .map_or(0, |(page, _)| page.abs_diff(job.page))
    }

    /// Saca los trabajos pedidos antes del último cambio de foco que quedan lejos.
    fn take_stale(&mut self) -> Vec<Job<T>> {
        let (stale, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(sequence, job)| {
                self.focus.get(&job.book).is_some_and(|(page, focused_at)| {
                    sequence < focused_at && page.abs_diff(job.page) > STALE_DISTANCE
                })
            });
        self.pending = keep;
        stale.into_iter().map(|(_, job)| job).collect()
    }

    /// Saca el trabajo más prioritario.
    fn pop(&mut self) -> Option<Job<T>> {
        let best = self
            .pending
            .iter()
            .enumerate()
            .min_by_key(|(_, (sequence, job))| {
                let (is_text, cost) = job.work.rank();
                (is_text, self.distance(job), cost, Reverse(*sequence))
            })
            .map(|(index, _)| index)?;
        Some(self.pending.swap_remove(best).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: BookId = BookId::new(1);

    fn job(page: u32, work: Work) -> Job<&'static str> {
        job_in(BOOK, page, work)
    }

    fn job_in(book: BookId, page: u32, work: Work) -> Job<&'static str> {
        Job {
            book,
            page,
            work,
            payload: "",
        }
    }

    fn render(page: u32) -> Job<&'static str> {
        job(page, Work::Render { width: 1536 })
    }

    fn order(scheduler: &mut Scheduler<&'static str>) -> Vec<(u32, Work)> {
        std::iter::from_fn(|| scheduler.pop())
            .map(|job| (job.page, job.work))
            .collect()
    }

    #[test]
    fn newest_request_goes_first_without_focus() {
        let mut scheduler = Scheduler::default();
        scheduler.push(render(1));
        scheduler.push(render(2));
        scheduler.push(render(3));
        assert_eq!(
            order(&mut scheduler)
                .iter()
                .map(|(page, _)| *page)
                .collect::<Vec<_>>(),
            [3, 2, 1]
        );
    }

    #[test]
    fn closest_to_focus_goes_first() {
        let mut scheduler = Scheduler::default();
        scheduler.focus(BOOK, 300);
        scheduler.push(render(302));
        scheduler.push(render(299));
        scheduler.push(render(300));
        scheduler.push(render(301));
        assert_eq!(
            order(&mut scheduler)
                .iter()
                .map(|(page, _)| *page)
                .collect::<Vec<_>>(),
            [300, 301, 299, 302]
        );
    }

    #[test]
    fn preview_goes_before_sharp_page_and_text_last() {
        let mut scheduler = Scheduler::default();
        scheduler.focus(BOOK, 10);
        scheduler.push(job(10, Work::Text));
        scheduler.push(job(11, Work::Render { width: 1536 }));
        scheduler.push(job(10, Work::Render { width: 1536 }));
        scheduler.push(job(10, Work::Render { width: 384 }));
        assert_eq!(
            order(&mut scheduler),
            [
                (10, Work::Render { width: 384 }),
                (10, Work::Render { width: 1536 }),
                (11, Work::Render { width: 1536 }),
                (10, Work::Text),
            ]
        );
    }

    #[test]
    fn far_jobs_requested_before_a_jump_are_stale() {
        let mut scheduler = Scheduler::default();
        scheduler.focus(BOOK, 0);
        scheduler.push(render(1));
        scheduler.push(render(2));
        scheduler.push(render(296));
        scheduler.focus(BOOK, 300);
        let stale: Vec<u32> = scheduler.take_stale().iter().map(|job| job.page).collect();
        assert_eq!(stale, [1, 2]);
        assert_eq!(order(&mut scheduler), [(296, Work::Render { width: 1536 })]);
    }

    #[test]
    fn requests_after_the_focus_change_are_never_stale() {
        // La petición de la página nueva puede llegar antes que el aviso de foco.
        let mut scheduler = Scheduler::default();
        scheduler.focus(BOOK, 0);
        scheduler.push(render(300));
        scheduler.focus(BOOK, 300);
        scheduler.push(render(5));
        assert!(scheduler.take_stale().is_empty());
    }

    #[test]
    fn focus_of_one_book_does_not_affect_another() {
        let other = BookId::new(2);
        let mut scheduler = Scheduler::default();
        scheduler.push(job_in(other, 500, Work::Render { width: 1536 }));
        scheduler.focus(BOOK, 0);
        assert!(scheduler.take_stale().is_empty());
        assert_eq!(scheduler.pop().map(|job| job.book), Some(other));
    }
}
