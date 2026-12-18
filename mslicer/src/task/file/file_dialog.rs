use std::path::Path;

use poll_promise::Promise;
use rfd::{AsyncFileDialog, FileHandle};

use crate::task::{PollResult, Task, TaskApp};

type Callback = Box<dyn FnOnce(&mut TaskApp, &Path, &mut Vec<Box<dyn Task>>)>;
type MultiCallback = Box<dyn FnOnce(&mut TaskApp, Vec<&Path>, &mut Vec<Box<dyn Task>>)>;

pub struct FileDialog {
    func: Option<Callback>,
    promise: Promise<Option<FileHandle>>,
}

pub struct MultiFileDialog {
    func: Option<MultiCallback>,
    promise: Promise<Option<Vec<FileHandle>>>,
}

impl FileDialog {
    fn new(
        file: impl Future<Output = Option<FileHandle>> + Send + 'static,
        callback: impl FnOnce(&mut TaskApp, &Path, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        let promise = Promise::spawn_async(file);
        Self {
            func: Some(Box::new(callback)),
            promise,
        }
    }

    pub fn pick_file(
        (name, extensions): (impl Into<String>, &[impl ToString]),
        callback: impl FnOnce(&mut TaskApp, &Path, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        let file = AsyncFileDialog::new()
            .add_filter(name, extensions)
            .pick_file();
        Self::new(file, callback)
    }

    pub fn save_file(
        filter: (impl Into<String>, &[impl ToString]),
        callback: impl FnOnce(&mut TaskApp, &Path, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        Self::save_file_with(filter, SaveOptions::default(), callback)
    }

    /// ORSA: wie [`Self::save_file`], mit Titel (unter macOS als Hinweis im Dialog, z. B. „Netz
    /// exportieren – inkl. 2 Löcher“), vorgeschlagenem Dateinamen und Startordner.
    pub fn save_file_with(
        (name, extensions): (impl Into<String>, &[impl ToString]),
        options: SaveOptions,
        callback: impl FnOnce(&mut TaskApp, &Path, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        let mut dialog = AsyncFileDialog::new().add_filter(name, extensions);
        if let Some(title) = options.title {
            dialog = dialog.set_title(title);
        }
        if let Some(file_name) = options.file_name {
            dialog = dialog.set_file_name(file_name);
        }
        if let Some(directory) = options.directory {
            dialog = dialog.set_directory(directory);
        }
        Self::new(dialog.save_file(), callback)
    }
}

/// ORSA: Vorgaben für [`FileDialog::save_file_with`] (alles optional).
#[derive(Clone, Debug, Default)]
pub struct SaveOptions {
    pub title: Option<String>,
    pub file_name: Option<String>,
    pub directory: Option<std::path::PathBuf>,
}

impl MultiFileDialog {
    fn new(
        file: impl Future<Output = Option<Vec<FileHandle>>> + Send + 'static,
        callback: impl FnOnce(&mut TaskApp, Vec<&Path>, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        let promise = Promise::spawn_async(file);
        Self {
            func: Some(Box::new(callback)),
            promise,
        }
    }

    pub fn pick_files(
        (name, extensions): (impl Into<String>, &[impl ToString]),
        callback: impl FnOnce(&mut TaskApp, Vec<&Path>, &mut Vec<Box<dyn Task>>) + 'static,
    ) -> Self {
        let file = AsyncFileDialog::new()
            .add_filter(name, extensions)
            .pick_files();
        Self::new(file, callback)
    }
}

impl Task for FileDialog {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let result = self.promise.ready();
        if let Some(data) = result
            && let Some(handle) = data
        {
            let path = handle.path();
            let mut tasks = Vec::new();
            self.func.take().unwrap()(app, path, &mut tasks);
            PollResult::complete().with_tasks(tasks)
        } else {
            PollResult::pending()
        }
    }
}

impl Task for MultiFileDialog {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let result = self.promise.ready();
        if let Some(data) = result
            && let Some(handle) = data
        {
            let paths = handle.iter().map(|x| x.path()).collect();
            let mut tasks = Vec::new();
            self.func.take().unwrap()(app, paths, &mut tasks);
            PollResult::complete().with_tasks(tasks)
        } else {
            PollResult::pending()
        }
    }
}
