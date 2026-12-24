use crate::error::Result;
use crate::model::{
    ArchiveInfo, CancelToken, CreateOptions, CreateReport, ExtractOptions, ExtractReport,
    ProgressSink, TestReport,
};

pub trait ArchiveReader: Send {
    fn info(&self) -> &ArchiveInfo;

    fn extract(
        &mut self,
        options: &ExtractOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ExtractReport>;

    fn test(&mut self, progress: &ProgressSink, cancel: &CancelToken) -> Result<TestReport>;
}

pub trait ArchiveWriter: Sized {
    fn create(
        options: &CreateOptions,
        progress: &ProgressSink,
        cancel: &CancelToken,
    ) -> Result<CreateReport>;
}
