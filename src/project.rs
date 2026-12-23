//! Le fichier projet : une archive zip qui contient une description en JSON
//! et les hauteurs brutes. Les futures couches (points, réglages d'export)
//! s'ajouteront comme nouvelles entrées.

use crate::heightfield::{Heightfield, MAX_SIDE_MM, MIN_SPACING_MM, samples_for};
use crate::limits::Limits;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const EXTENSION: &str = "terrain";
const FORMAT: &str = "terrain-for-maker";
const VERSION: u32 = 1;
const MANIFEST: &str = "projet.json";
const HEIGHTS: &str = "hauteurs.f32";

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("accès au fichier impossible : {0}")]
    Io(#[from] std::io::Error),
    #[error("ce fichier n'est pas un projet de terrain valide ({0})")]
    Invalid(String),
    #[error("ce projet vient d'une version plus récente de l'application (format {0})")]
    TooRecent(u32),
}

impl From<zip::result::ZipError> for ProjectError {
    fn from(e: zip::result::ZipError) -> Self {
        match e {
            zip::result::ZipError::Io(e) => Self::Io(e),
            _ => Self::Invalid("archive illisible".into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    cols: usize,
    rows: usize,
    spacing_mm: f32,
    base_mm: f32,
    #[serde(default)]
    limits: Option<Limits>,
}

pub struct Project {
    pub field: Heightfield,
    /// Épaisseur de matière sous le point le plus bas.
    pub base_mm: f32,
    /// Hauteurs à ne pas dépasser, si elles sont activées.
    pub limits: Option<Limits>,
}

impl Project {
    pub fn new(width_mm: f32, depth_mm: f32, spacing: f32) -> Self {
        Self {
            field: Heightfield::flat(width_mm, depth_mm, spacing),
            base_mm: 3.0,
            limits: None,
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        replace_file(path, |file| {
            let mut zip = ZipWriter::new(BufWriter::new(file));
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Zstd);
            let manifest = Manifest {
                format: FORMAT.into(),
                version: VERSION,
                cols: self.field.cols(),
                rows: self.field.rows(),
                spacing_mm: self.field.spacing(),
                base_mm: self.base_mm,
                limits: self.limits,
            };
            zip.start_file(MANIFEST, options)?;
            zip.write_all(&serde_json::to_vec_pretty(&manifest).map_err(std::io::Error::from)?)?;
            zip.start_file(HEIGHTS, options)?;
            for line in self.field.data().chunks(self.field.cols()) {
                let bytes: Vec<u8> = line.iter().flat_map(|h| h.to_le_bytes()).collect();
                zip.write_all(&bytes)?;
            }
            zip.finish()?.flush()?;
            Ok(())
        })
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let invalid = |m: &str| ProjectError::Invalid(m.into());
        let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        let mut json = Vec::new();
        zip.by_name(MANIFEST)?
            .take(1 << 20)
            .read_to_end(&mut json)?;
        let m: Manifest =
            serde_json::from_slice(&json).map_err(|_| invalid("description illisible"))?;
        if m.format != FORMAT {
            return Err(invalid("format inconnu"));
        }
        if m.version > VERSION {
            return Err(ProjectError::TooRecent(m.version));
        }
        // Un fichier abîmé ne doit pas provoquer une allocation démesurée.
        let limit = samples_for(MAX_SIDE_MM, MIN_SPACING_MM);
        if !(2..=limit).contains(&m.cols)
            || !(2..=limit).contains(&m.rows)
            || !(m.spacing_mm.is_finite() && m.spacing_mm > 0.0)
            || !(m.base_mm.is_finite() && m.base_mm > 0.0)
            || m.limits.is_some_and(|l| !l.is_valid())
        {
            return Err(invalid("dimensions hors limites"));
        }
        let expected = m.cols * m.rows * 4;
        let mut bytes = Vec::with_capacity(expected);
        zip.by_name(HEIGHTS)?
            .take(expected as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != expected {
            return Err(invalid("hauteurs incomplètes"));
        }
        let data: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if !data.iter().all(|h| h.is_finite()) {
            return Err(invalid("hauteurs illisibles"));
        }
        Ok(Self {
            field: Heightfield::from_data(m.cols, m.rows, m.spacing_mm, data),
            base_mm: m.base_mm,
            limits: m.limits,
        })
    }
}

/// Écrit à côté puis remplace le fichier d'un coup : une panne en cours
/// d'écriture ne détruit pas la version précédente.
pub fn replace_file<E: From<std::io::Error>>(
    path: &Path,
    write: impl FnOnce(&File) -> Result<(), E>,
) -> Result<(), E> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temporary: PathBuf = path.with_file_name(name);
    let result = File::create(&temporary)
        .map_err(E::from)
        .and_then(|file| {
            write(&file)?;
            Ok(file.sync_all()?)
        })
        .and_then(|()| Ok(std::fs::rename(&temporary, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Project {
        let (cols, rows) = (151, 101);
        let data = (0..cols * rows)
            .map(|i| (i as f32 * 0.01).sin() * 8.0)
            .collect();
        Project {
            field: Heightfield::from_data(cols, rows, 0.7, data),
            base_mm: 4.5,
            limits: Some(Limits {
                min_mm: -8.5,
                max_mm: 9.0,
            }),
        }
    }

    #[test]
    fn a_project_survives_saving_and_loading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("île d'essai.terrain");
        let p = sample();
        p.save(&path).unwrap();
        p.save(&path).unwrap(); // Le remplacement d'un fichier existant marche.
        let q = Project::load(&path).unwrap();
        assert_eq!(p.field.data(), q.field.data());
        assert_eq!((q.field.cols(), q.field.rows()), (151, 101));
        assert_eq!((q.field.spacing(), q.base_mm), (0.7, 4.5));
        assert_eq!(p.limits, q.limits);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_save_keeps_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        std::fs::write(&path, b"avant").unwrap();
        let r: Result<(), std::io::Error> =
            replace_file(&path, |_| Err(std::io::Error::other("disque plein")));
        assert!(r.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"avant");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn damaged_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        sample().save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(Project::load(&path).is_err());
        std::fs::write(&path, b"bonjour").unwrap();
        assert!(matches!(
            Project::load(&path),
            Err(ProjectError::Invalid(_))
        ));
        assert!(matches!(
            Project::load(&dir.path().join("absent")),
            Err(ProjectError::Io(_))
        ));
    }

    fn with_manifest(json: &str) -> Result<Project, ProjectError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        zip.start_file(
            MANIFEST,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(json.as_bytes()).unwrap();
        zip.finish().unwrap();
        Project::load(&path)
    }

    #[test]
    fn a_project_from_before_the_limits_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(
            br#"{"format":"terrain-for-maker","version":1,"cols":2,"rows":2,"spacing_mm":1.0,"base_mm":3.0}"#,
        )
        .unwrap();
        zip.start_file(HEIGHTS, options).unwrap();
        zip.write_all(&[0; 16]).unwrap();
        zip.finish().unwrap();
        assert_eq!(Project::load(&path).unwrap().limits, None);
    }

    #[test]
    fn newer_or_oversized_projects_are_refused() {
        let json = |version: u32, cols: usize| {
            format!(
                r#"{{"format":"terrain-for-maker","version":{version},"cols":{cols},"rows":10,"spacing_mm":1.0,"base_mm":3.0}}"#
            )
        };
        assert!(matches!(
            with_manifest(&json(2, 10)),
            Err(ProjectError::TooRecent(2))
        ));
        assert!(matches!(
            with_manifest(&json(1, 9_000_000)),
            Err(ProjectError::Invalid(_))
        ));
    }
}
