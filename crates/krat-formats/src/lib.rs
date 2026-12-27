#![forbid(unsafe_code)]

pub mod edit;
pub mod kgb;
pub mod legacy;
pub mod preview;
pub mod rar;
pub mod sevenz;
pub mod split;
pub mod update;
mod util;
pub mod zip;
#[cfg(feature = "zpaq")]
pub mod zpaq;

use std::path::Path;

use krat_core::{
    ArchiveInfo, ArchiveReader, CancelToken, CreateOptions, CreateReport, ExtractOptions,
    ExtractReport, Format, KgbFlavor, OpenOptions, ProgressSink, Result, TestReport,
};

pub use edit::{
    convert_archive, create_archive_volumes, delete_entries, rename_entry, ConvertOptions,
    EditOptions,
};
pub use kgb::{KgbArchive, KgbLegacyArchive};
pub use legacy::LegacyReader;
pub use preview::{preview_entry, PreviewData};
pub use rar::{rar_creator_available, rar_creator_path, RarReader};
pub use sevenz::SevenZReader;
pub use split::{
    is_split, join_split, looks_like_split_part, open_split_archive, split_archive,
    split_parts_for, SplitArchiveReader, SplitOptions,
};
pub use update::{update_archive, UpdateOptions};
pub use zip::ZipReader;
#[cfg(feature = "zpaq")]
pub use zpaq::{zpaq_helper_run, ZpaqArchive};

pub fn zpaq_supported() -> bool {
    cfg!(feature = "zpaq")
}

impl ArchiveReader for ZipReader {
    fn info(&self) -> &ArchiveInfo {
        ZipReader::info(self)
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        ZipReader::extract(self, options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        ZipReader::test(self, progress, cancel)
    }
}

impl ArchiveReader for SevenZReader {
    fn info(&self) -> &ArchiveInfo {
        SevenZReader::info(self)
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        SevenZReader::extract(self, options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        SevenZReader::test(self, progress, cancel)
    }
}

impl ArchiveReader for RarReader {
    fn info(&self) -> &ArchiveInfo {
        RarReader::info(self)
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        RarReader::extract(self, options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        RarReader::test(self, progress, cancel)
    }
}

#[cfg(feature = "zpaq")]
fn open_zpaq(path: &Path, options: OpenOptions) -> Result<Box<dyn ArchiveReader>> {
    Ok(Box::new(ZpaqArchive::open(path, options)?))
}

#[cfg(not(feature = "zpaq"))]
fn open_zpaq(_path: &Path, _options: OpenOptions) -> Result<Box<dyn ArchiveReader>> {
    Err(krat_core::KratError::UnsupportedFeature(
        "ZPAQ support is an optional Cargo feature; rebuild with `--features zpaq`".into(),
    ))
}

#[cfg(feature = "zpaq")]
fn create_zpaq_dispatch(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    zpaq::create_zpaq(options, progress, cancel)
}

#[cfg(not(feature = "zpaq"))]
fn create_zpaq_dispatch(
    _options: &CreateOptions,
    _progress: &ProgressSink,
    _cancel: &CancelToken,
) -> Result<CreateReport> {
    Err(krat_core::KratError::UnsupportedFeature(
        "ZPAQ support is an optional Cargo feature; rebuild with `--features zpaq`".into(),
    ))
}

pub(crate) fn sniff_with_hint(path: &Path, hint: Option<&Path>) -> Result<krat_core::Detection> {
    match krat_core::sniff(path) {
        Ok(detection) => Ok(detection),
        Err(krat_core::KratError::UnsupportedFormat(_))
            if hint.is_some_and(krat_core::looks_like_zpaq_name) =>
        {
            Ok(krat_core::Detection {
                format: Format::Zpaq,
                description: "ZPAQ archive (encrypted header or extension-detected)".into(),
                kgb_flavor: None,
            })
        }
        Err(err) => Err(err),
    }
}

fn open_archive_source(
    path: &Path,
    options: OpenOptions,
    hint: Option<&Path>,
) -> Result<Box<dyn ArchiveReader>> {
    let detection = sniff_with_hint(path, hint)?;
    match detection.format {
        Format::Zip => Ok(Box::new(ZipReader::open(path, options)?)),
        Format::SevenZip => Ok(Box::new(SevenZReader::open(path, options)?)),
        Format::Rar => Ok(Box::new(RarReader::open(path, options)?)),
        Format::Kgb => match detection.kgb_flavor {
            Some(KgbFlavor::Krat) => Ok(Box::new(KgbArchive::open(path, options)?)),
            _ => Ok(Box::new(KgbLegacyArchive::open(path, options)?)),
        },
        Format::Zpaq => open_zpaq(path, options),
        Format::Lha | Format::Arj | Format::Zoo | Format::Arc | Format::Pak | Format::Cab => Ok(
            Box::new(LegacyReader::open(path, options, detection.format)?),
        ),
    }
}

pub fn open_archive(path: &Path, options: OpenOptions) -> Result<Box<dyn ArchiveReader>> {
    if split::split_parts_for(path).is_some() {
        return split::open_split_archive(path, options, |temp, opts| {
            open_archive_source(temp, opts, Some(path))
        });
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if ext.len() >= 3 && ext.chars().all(|c| c.is_ascii_digit()) && ext != "001" {
            return Err(krat_core::KratError::Other(format!(
                "{} is part {ext} of a split archive; open the .001 file instead",
                path.display()
            )));
        }
    }
    open_archive_source(path, options, Some(path))
}

pub fn open_with_password(path: &Path, password: Option<String>) -> Result<Box<dyn ArchiveReader>> {
    open_archive(path, OpenOptions::with_password(password))
}

pub fn list_archive(path: &Path, password: Option<String>) -> Result<ArchiveInfo> {
    let reader = open_archive(path, OpenOptions::with_password(password))?;
    Ok(reader.info().clone())
}

pub fn test_archive(
    path: &Path,
    password: Option<String>,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<TestReport> {
    let mut reader = open_archive(path, OpenOptions::with_password(password))?;
    reader.test(progress, cancel)
}

pub fn extract_archive(
    path: &Path,
    password: Option<String>,
    options: &ExtractOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<ExtractReport> {
    let mut reader = open_archive(path, OpenOptions::with_password(password))?;
    reader.extract(options, progress, cancel)
}

pub fn create_archive(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    match options.format {
        Format::Zip => zip::create_zip(options, progress, cancel),
        Format::SevenZip => sevenz::create_sevenz(options, progress, cancel),
        Format::Kgb => kgb::create_kgb_archive(options, progress, cancel),
        Format::Rar => rar::create_rar(options, progress, cancel),
        Format::Zpaq => create_zpaq_dispatch(options, progress, cancel),
        Format::Lha
        | Format::Arj
        | Format::Zoo
        | Format::Arc
        | Format::Pak
        | Format::Cab => Err(krat_core::KratError::UnsupportedFeature(format!(
            "creating {} archives is read-only in Krat; legacy formats are supported for extraction only. Choose ZIP, 7z, KGB or ZPAQ to create an archive.",
            options.format.label()
        ))),
    }
}
