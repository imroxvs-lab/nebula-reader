//! Lectura de archivos sólidos (RAR y 7z) sin volver a empezar en cada página.
//!
//! En un archivo sólido cada entrada depende de las anteriores: leer la página
//! 100 obliga a descomprimir las 99 primeras. Si cada lectura empezara desde el
//! principio, pasar páginas costaría cada vez más. Aquí un hilo conserva el
//! descompresor en el punto en que se quedó, de modo que seguir leyendo hacia
//! delante solo descomprime lo nuevo; únicamente volver atrás obliga a empezar
//! otra vez.
//!
//! Hace falta un hilo porque el descompresor RAR no se puede mover entre hilos
//! y el de 7z solo se puede recorrer desde dentro de una función. Si pasa un
//! rato sin peticiones termina y libera el descompresor (decenas de MB); la
//! siguiente lectura crea otro.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{rar, sevenz};
use crate::error::{CoreError, CoreResult};

/// Tiempo sin peticiones tras el que se libera el descompresor: más de lo que
/// se tarda en leer una página, para no volver a empezar mientras se lee.
const IDLE_CLOSE: Duration = Duration::from_secs(120);

/// Entradas leídas: ordinal dentro del archivo y contenido.
pub(super) type Entries = Vec<(usize, Vec<u8>)>;

/// Petición al hilo lector.
#[derive(Debug)]
pub(super) struct Request {
    /// Ordinal de la entrada pedida.
    pub(super) target: usize,
    /// Otras entradas que se conservan si se descomprimen de camino.
    pub(super) keep: Vec<usize>,
    /// Tamaño máximo de cada entrada.
    pub(super) limit: u64,
    /// Entradas leídas; la pedida es siempre la última.
    pub(super) reply: mpsc::Sender<CoreResult<Entries>>,
}

/// Peticiones que recibe el hilo lector.
pub(super) struct Requests {
    receiver: mpsc::Receiver<Request>,
    idle: Duration,
}

impl Requests {
    /// Espera la siguiente petición; `None` si hay que terminar, porque se cerró
    /// el archivo o porque nadie lee desde hace un rato.
    pub(super) fn next(&self) -> Option<Request> {
        self.receiver.recv_timeout(self.idle).ok()
    }
}

/// Archivo sólido con su descompresor.
#[derive(Debug)]
pub(super) struct SolidReader {
    path: PathBuf,
    format: Format,
    idle: Duration,
    /// Se crea en la primera lectura: para indexar las páginas no hace falta.
    worker: Option<Worker>,
}

#[derive(Debug, Clone)]
enum Format {
    Rar,
    SevenZ(Arc<sevenz_rust2::Archive>),
}

impl SolidReader {
    pub(super) fn rar(path: &Path) -> Self {
        Self::new(path, Format::Rar)
    }

    pub(super) fn seven_z(path: &Path, archive: sevenz_rust2::Archive) -> Self {
        Self::new(path, Format::SevenZ(Arc::new(archive)))
    }

    fn new(path: &Path, format: Format) -> Self {
        Self {
            path: path.to_path_buf(),
            format,
            idle: IDLE_CLOSE,
            worker: None,
        }
    }

    /// Lee la entrada `target` y, de las de `keep`, las que se descompriman de
    /// camino. La pedida es la última del resultado.
    pub(super) fn read(
        &mut self,
        target: usize,
        keep: &[usize],
        limit: u64,
    ) -> CoreResult<Entries> {
        // Si el hilo terminó por inactividad, la petición se pierde sin
        // respuesta y se repite con uno nuevo.
        for _ in 0..2 {
            let worker = match &mut self.worker {
                Some(worker) => worker,
                empty => empty.insert(Worker::start(&self.path, self.format.clone(), self.idle)?),
            };
            let (reply, response) = mpsc::channel();
            worker.send(Request {
                target,
                keep: keep.to_vec(),
                limit,
                reply,
            });
            if let Ok(result) = response.recv() {
                return result;
            }
            self.worker = None;
        }
        Err(CoreError::Archive {
            path: self.path.clone(),
            reason: "el lector del archivo se detuvo".to_owned(),
        })
    }
}

#[derive(Debug)]
struct Worker {
    /// `None` solo mientras se destruye: cerrar el canal detiene el hilo.
    requests: Option<mpsc::Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(path: &Path, format: Format, idle: Duration) -> CoreResult<Self> {
        let (sender, receiver) = mpsc::channel();
        let requests = Requests { receiver, idle };
        let owned = path.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("archivo-solido".to_owned())
            .spawn(move || match format {
                Format::Rar => rar::serve(&owned, &requests),
                Format::SevenZ(archive) => sevenz::serve(&owned, &archive, &requests),
            })
            .map_err(|e| CoreError::io(path, e))?;
        Ok(Self {
            requests: Some(sender),
            thread: Some(thread),
        })
    }

    fn send(&self, request: Request) {
        // Si el hilo terminó, la petición se pierde y con ella su canal de
        // respuesta: quien espera se entera al no recibir nada.
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
    }
}

impl Drop for Worker {
    /// Espera a que el hilo cierre el archivo, para que se pueda mover o borrar.
    fn drop(&mut self) {
        drop(self.requests.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)] // Infraestructura de test.

    use super::*;

    #[test]
    fn reading_continues_after_the_worker_stops_by_inactivity() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/solid.cbr");
        let mut reader = SolidReader::rar(&path);
        reader.idle = Duration::from_millis(1);
        let first = reader.read(0, &[], u64::MAX).expect("primera lectura");

        while let Some(thread) = reader.worker.as_ref().and_then(|w| w.thread.as_ref())
            && !thread.is_finished()
        {
            std::thread::yield_now();
        }

        let again = reader
            .read(0, &[], u64::MAX)
            .expect("lectura tras la pausa");
        assert_eq!(first, again);
    }
}
