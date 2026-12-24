use std::path::Path;

use krat_core::{
    ArchiveInfo, ArchiveReader, CancelToken, CreateOptions, CreateReport, ExtractOptions,
    ExtractReport, OpenOptions, ProgressSink, Result, TestReport,
};
use krat_paq6::{KgbReader, LegacyKgbReader};

pub struct KgbArchive {
    info: ArchiveInfo,
    inner: KgbReader,
}

impl KgbArchive {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let inner = KgbReader::open(path, options.password)?;
        let info = inner.info();
        Ok(Self { info, inner })
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        self.inner.extract(options, progress, cancel)
    }

    pub fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        self.inner.test(progress, cancel)
    }
}

pub fn create_kgb_archive(
    options: &CreateOptions,
    progress: &ProgressSink,
    cancel: &CancelToken,
) -> Result<CreateReport> {
    krat_paq6::create_kgb(options, progress, cancel)
}

impl ArchiveReader for KgbArchive {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        self.inner.extract(options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        self.inner.test(progress, cancel)
    }
}

pub struct KgbLegacyArchive {
    info: ArchiveInfo,
    inner: LegacyKgbReader,
}

impl KgbLegacyArchive {
    pub fn open(path: &Path, options: OpenOptions) -> Result<Self> {
        let inner = LegacyKgbReader::open(path, options.password)?;
        let info = inner.info();
        Ok(Self { info, inner })
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    pub fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        self.inner.extract(options, progress, cancel)
    }

    pub fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        self.inner.test(progress, cancel)
    }
}

impl ArchiveReader for KgbLegacyArchive {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport> {
        self.inner.extract(options, progress, cancel)
    }

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport> {
        self.inner.test(progress, cancel)
    }
}
