//! Backend 7z (CB7).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sevenz_rust2::{Archive, ArchiveReader, BlockDecoder, Error, Password};

use super::solid::{Entries, Request, Requests};
use super::{RawEntry, missing};
use crate::error::{CoreError, CoreResult};

/// Archivo 7z no sólido: cada entrada se descomprime por separado.
pub(super) struct SevenZ {
    reader: ArchiveReader<File>,
}

impl std::fmt::Debug for SevenZ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SevenZ").finish_non_exhaustive()
    }
}

/// Lee el índice del archivo.
pub(super) fn list(path: &Path) -> CoreResult<(Archive, Vec<RawEntry>)> {
    let archive = Archive::open(path).map_err(|e| sevenz_error(path, e))?;
    let entries = archive
        .files
        .iter()
        .enumerate()
        .map(|(ordinal, entry)| RawEntry {
            ordinal,
            name: entry.name.replace('\\', "/"),
            is_file: !entry.is_directory && entry.has_stream,
            encrypted: false,
        })
        .collect();
    Ok((archive, entries))
}

impl SevenZ {
    pub(super) fn new(path: &Path, archive: Archive) -> CoreResult<Self> {
        let file = File::open(path).map_err(|e| CoreError::io(path, e))?;
        Ok(Self {
            reader: ArchiveReader::from_archive(archive, file, Password::empty()),
        })
    }

    /// Lee una entrada por su ordinal.
    pub(super) fn read(&mut self, path: &Path, target: usize, limit: u64) -> CoreResult<Vec<u8>> {
        let entry = self
            .reader
            .archive()
            .files
            .get(target)
            .ok_or_else(|| missing(path, target))?;
        if entry.size > limit {
            return Err(CoreError::PageTooLarge {
                index: target,
                limit,
            });
        }
        let name = entry.name.clone();
        self.reader
            .read_file(&name)
            .map_err(|e| sevenz_error(path, e))
    }
}

/// Atiende peticiones sobre un archivo sólido hasta que no llegan más.
pub(super) fn serve(path: &Path, archive: &Archive, requests: &Requests) {
    let mut pending = None;
    while let Some(request) = pending.take().or_else(|| requests.next()) {
        pending = serve_block(path, archive, request, requests);
    }
}

/// Descomprime el bloque de `first` desde el principio y atiende, sin
/// reiniciarlo, las peticiones que sigan hacia delante dentro de él. Devuelve
/// la primera que obliga a empezar de nuevo (hacia atrás o en otro bloque).
fn serve_block(
    path: &Path,
    archive: &Archive,
    first: Request,
    requests: &Requests,
) -> Option<Request> {
    let block_of = |ordinal: usize| {
        let blocks = &archive.stream_map.file_block_index;
        blocks.get(ordinal).copied().flatten()
    };
    let opened = block_of(first.target)
        .ok_or_else(|| missing(path, first.target))
        .and_then(|block| {
            let file = File::open(path).map_err(|e| CoreError::io(path, e))?;
            Ok((block, file))
        });
    let (block, mut file) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = first.reply.send(Err(error));
            return None;
        }
    };

    let mut next_ordinal = archive.stream_map.block_first_file_index[block];
    let mut current = Some(first);
    let mut found = Entries::new();
    // Un solo hilo: con varios, el descompresor guardaría en memoria trozos
    // enteros ya descomprimidos (cientos de MB) mientras se lee la página.
    let result = BlockDecoder::new(1, block, archive, &Password::empty(), &mut file)
        .for_each_entries(&mut |entry, data| {
            let ordinal = next_ordinal;
            next_ordinal += 1;
            let Some(request) = &current else {
                return Ok(false);
            };
            let is_target = ordinal == request.target;
            let fits = entry.size <= request.limit;
            if fits && (is_target || request.keep.contains(&ordinal)) {
                let mut bytes = Vec::with_capacity(usize::try_from(entry.size).unwrap_or_default());
                data.take(request.limit).read_to_end(&mut bytes)?;
                found.push((ordinal, bytes));
            }
            if !is_target {
                return Ok(true);
            }
            let _ = request.reply.send(if fits {
                Ok(std::mem::take(&mut found))
            } else {
                Err(CoreError::PageTooLarge {
                    index: ordinal,
                    limit: request.limit,
                })
            });
            found.clear();
            // El descompresor espera aquí, en su sitio, a la siguiente petición.
            current = requests.next();
            Ok(current
                .as_ref()
                .is_some_and(|next| next.target > ordinal && block_of(next.target) == Some(block)))
        });

    let request = current?;
    let error = match result {
        Ok(false) => return Some(request),
        Ok(true) => missing(path, request.target),
        Err(error) => sevenz_error(path, error),
    };
    let _ = request.reply.send(Err(error));
    None
}

fn sevenz_error(path: &Path, error: Error) -> CoreError {
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => {
            CoreError::Protected(path.to_path_buf())
        }
        other => CoreError::Archive {
            path: path.to_path_buf(),
            reason: other.to_string(),
        },
    }
}
