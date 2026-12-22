//! Backend RAR (CBR) sobre la biblioteca oficial UnRAR.
//!
//! RAR solo admite lectura secuencial: para llegar a una entrada hay que
//! recorrer las cabeceras desde el principio. En archivos normales saltar una
//! entrada es barato y [`read`] abre el archivo cada vez; en los sólidos hay que
//! descomprimir todo lo anterior, y [`serve`] conserva el punto de lectura.

use std::path::Path;

use unrar::error::{Code, UnrarError};
use unrar::{Archive, CursorBeforeHeader, OpenArchive, Process};

use super::solid::{Entries, Requests};
use super::{RawEntry, missing};
use crate::error::{CoreError, CoreResult};

/// Entradas de un RAR.
pub(super) struct Listing {
    /// Entradas en el orden en que aparecen en el archivo.
    pub(super) entries: Vec<RawEntry>,
    /// Si el archivo es sólido.
    pub(super) solid: bool,
}

/// Lista las entradas del archivo.
pub(super) fn list(path: &Path) -> CoreResult<Listing> {
    let listing = Archive::new(path)
        .open_for_listing()
        .map_err(|e| rar_error(path, &e))?;
    let solid = listing.is_solid();
    let mut entries = Vec::new();
    for (ordinal, header) in listing.enumerate() {
        let header = header.map_err(|e| rar_error(path, &e))?;
        entries.push(RawEntry {
            ordinal,
            name: header.filename.to_string_lossy().replace('\\', "/"),
            is_file: header.is_file(),
            encrypted: header.is_encrypted(),
        });
    }
    Ok(Listing { entries, solid })
}

/// Archivo abierto justo antes de la entrada `next`.
struct Cursor {
    archive: OpenArchive<Process, CursorBeforeHeader>,
    next: usize,
}

/// Lee una entrada por su ordinal abriendo el archivo solo para ella.
pub(super) fn read(path: &Path, target: usize, limit: u64) -> CoreResult<Vec<u8>> {
    advance(path, &mut None, target, &[], limit)?
        .pop()
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| missing(path, target))
}

/// Atiende peticiones sobre un archivo sólido hasta que no llegan más.
pub(super) fn serve(path: &Path, requests: &Requests) {
    let mut cursor = None;
    while let Some(request) = requests.next() {
        let result = advance(
            path,
            &mut cursor,
            request.target,
            &request.keep,
            request.limit,
        );
        let _ = request.reply.send(result);
    }
}

/// Avanza hasta `target` desde donde esté el cursor (o desde el principio si ya
/// lo pasó) y lo deja justo detrás. Tras un error, la próxima lectura vuelve a
/// abrir el archivo.
fn advance(
    path: &Path,
    cursor: &mut Option<Cursor>,
    target: usize,
    keep: &[usize],
    limit: u64,
) -> CoreResult<Entries> {
    let Cursor { mut archive, next } = match cursor.take().filter(|c| c.next <= target) {
        Some(cursor) => cursor,
        None => Cursor {
            archive: Archive::new(path)
                .open_for_processing()
                .map_err(|e| rar_error(path, &e))?,
            next: 0,
        },
    };
    let mut found = Entries::new();
    for ordinal in next..=target {
        let Some(header) = archive.read_header().map_err(|e| rar_error(path, &e))? else {
            break;
        };
        let fits = header.entry().unpacked_size <= limit;
        if ordinal == target && !fits {
            return Err(CoreError::PageTooLarge {
                index: target,
                limit,
            });
        }
        archive = if ordinal == target || (fits && keep.contains(&ordinal)) {
            let (bytes, rest) = header.read().map_err(|e| rar_error(path, &e))?;
            found.push((ordinal, bytes));
            rest
        } else {
            header.skip().map_err(|e| rar_error(path, &e))?
        };
        if ordinal == target {
            *cursor = Some(Cursor {
                archive,
                next: target + 1,
            });
            return Ok(found);
        }
    }
    Err(missing(path, target))
}

fn rar_error(path: &Path, error: &UnrarError) -> CoreError {
    match error.code {
        Code::MissingPassword | Code::BadPassword => CoreError::Protected(path.to_path_buf()),
        Code::EOpen if !path.exists() => CoreError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "no existe"),
        ),
        _ => CoreError::Archive {
            path: path.to_path_buf(),
            reason: error.to_string(),
        },
    }
}
