//! An exporter that lets a test act as each export begins. The crate's own tests take it from here too
//! (`src/lib.rs`), so it names nothing of the crate.

use std::sync::Arc;

use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings};
use effectcraft_engine::render_queue::{ExportJob, ExportResult, Exporter};

/// `exporter`, handing each job to `begins` before it exports it.
pub fn before_export(exporter: Arc<dyn Exporter>, begins: impl Fn(&ExportJob) + Send + Sync + 'static) -> Arc<dyn Exporter> {
    Arc::new(BeforeExport(exporter, begins))
}

struct BeforeExport<F>(Arc<dyn Exporter>, F);

impl<F: Fn(&ExportJob) + Send + Sync> Exporter for BeforeExport<F> {
    fn formats(&self) -> Vec<OutputFormat> {
        self.0.formats()
    }
    fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
        self.0.supports_skip_existing(settings)
    }
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        self.1(job);
        self.0.export(job, progress)
    }
}
