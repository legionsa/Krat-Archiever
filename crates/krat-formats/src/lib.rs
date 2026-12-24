#![forbid(unsafe_code)]

pub mod kgb;
pub mod rar;
pub mod sevenz;
mod util;
pub mod zip;
#[cfg(feature = "zpaq")]
pub mod zpaq;

use std::path::Path;

use krat_core::{
    ArchiveInfo, ArchiveReader, CancelToken, CreateOptions, CreateReport, ExtractOptions,
    ExtractReport, Format, KgbFlavor, KratError, OpenOptions, ProgressSink, Result, TestReport,
};

pub use kgb::KgbArchive;
pub use rar::RarReader;
pub use sevenz::SevenZReader;
pub use zip::ZipReader;
#[cfg(feature = "zpaq")]
pub use zpaq::ZpaqArchive;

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
    Err(KratError::UnsupportedFeature(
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
    Err(KratError::UnsupportedFeature(
        "ZPAQ support is an optional Cargo feature; rebuild with `--features zpaq`".into(),
    ))
}

pub fn open_archive(path: &Path, options: OpenOptions) -> Result<Box<dyn ArchiveReader>> {
    let detection = krat_core::sniff(path)?;
    match detection.format {
        Format::Zip => Ok(Box::new(ZipReader::open(path, options)?)),
        Format::SevenZip => Ok(Box::new(SevenZReader::open(path, options)?)),
        Format::Rar => Ok(Box::new(RarReader::open(path, options)?)),
        Format::Kgb => match detection.kgb_flavor {
            Some(KgbFlavor::Krat) => Ok(Box::new(KgbArchive::open(path, options)?)),
            _ => Err(KratError::UnsupportedFeature(
                "this is a legacy 2006-era KGB/PAQ6 archive (KGB_arch / KGB2). Bit-exact legacy PAQ6 decoding is not implemented in this build; extract it with the original KGB Archiver and re-pack with Krat if you want a modern .kgb.".into(),
            )),
        },
        Format::Zpaq => open_zpaq(path, options),
    }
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
    }
}
