use std::{mem, path::PathBuf, sync::Arc};

use clone_macro::clone;
use common::{
    progress::{CombinedProgress, Progress},
    serde::DynamicSerializer,
    slice::{
        Layer, SliceConfig,
        format::{Format, RasterFormat},
    },
};
use image::RgbaImage;

use super::open::OpenWatch;
use crate::{
    core::{
        config::printers::GooTarget,
        slice::{SliceOperation, result::GenericSliceData},
    },
    task::{PollResult, Task, TaskApp, TaskStatus, thread::{TaskResult, TaskThread}},
};

pub struct SaveSliced {
    progress: CombinedProgress<2>,
    file_name: String,
    handle: TaskThread<()>,
}

impl SaveSliced {
    pub fn new(
        (format, file, config, preview): (Format, GenericSliceData, SliceConfig, Arc<RgbaImage>),
        goo: GooTarget,
        file_name: String,
        callback: impl FnOnce(Vec<u8>) + Send + 'static,
    ) -> Self {
        let progress = CombinedProgress::new();
        let handle = TaskThread::spawn(clone!([progress], move || {
            let file = file.file_for(&progress[0], &config, &preview, format, &goo);

            let mut serializer = DynamicSerializer::new();
            file.serialize(&mut serializer, &progress[1]);
            callback(serializer.into_inner());
        }));
        SaveSliced {
            progress,
            file_name,
            handle,
        }
    }
}

impl Task for SaveSliced {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let result = self.handle.poll(app, tr!("Failed to Write Slice Result"));
        // mslicer-ai: Zustandszeichen am Reiter „Drucken“
        if matches!(result, TaskResult::Completed(_)) {
            app.state.print_exported = true;
        }
        result.into_poll_result(|_| PollResult::complete())
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: tr!("Writing Slice Result").into(),
            details: Some(format!("Saving to {}", self.file_name)),
            progress: self.progress.progress(),
        })
    }
}

pub struct LoadSliced {
    progress: Progress,
    operation: Option<SliceOperation>,
    path: PathBuf,

    handle: TaskThread<(SliceConfig, Vec<Layer>, Vec<RgbaImage>)>,
    /// ORSA: Öffnen im Aufgaben-Thread beobachten (Hinweis bei hängender Freigabe)
    watch: OpenWatch,
}

impl LoadSliced {
    pub fn new(path: PathBuf) -> Self {
        let progress = Progress::new();
        let operation = SliceOperation::new(
            Progress::already_complete(),
            CombinedProgress::already_complete(),
            None,
        );

        let watch = OpenWatch::new(&path);
        let handle = TaskThread::spawn(clone!([path, progress, watch], move || {
            let ext = path.extension().unwrap().to_string_lossy();
            let format = RasterFormat::from_extension(&ext).unwrap();

            // ORSA: Meldung im Fehlerdialog verständlich (statt „os error …“)
            let file = watch.open(&path).unwrap_or_else(|err| panic!("{err}"));
            let file = slicer::util::load_sliced(&format, file).unwrap();
            (file.slice_config(), file.layers(&progress), file.previews())
        }));

        Self {
            progress,
            operation: Some(operation),
            path,

            handle,
            watch,
        }
    }
}

impl Task for LoadSliced {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.watch.poll_hint(app.popup);
        self.handle
            .poll(app, tr!("Failed to Load Sliced File"))
            .into_poll_result(|(config, layers, image)| {
                app.config.ui.recents.add_recent(mem::take(&mut self.path));

                let operation = self.operation.take().unwrap();
                operation.add_raster_result(config, layers, None);
                (image.into_iter()).for_each(|x| operation.add_preview(x));
                operation.set_loaded();

                app.slice_operation.replace(operation);
                app.state.print_exported = false;
                app.panels.show_layers();

                PollResult::complete()
            })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: self.watch.status_name(tr!("Load Sliced")),
            details: (self.path.file_name())
                .map(|name| format!("Loading {}", name.to_string_lossy())),
            progress: self.progress.progress(),
        })
    }
}
