use std::{
    borrow::Cow,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
};

use crate::{
    app_ref_type,
    core::{
        config::Config, history::History, project::Project, slice::SliceOperation, state::UiState,
    },
    interface::{panels::Panels, popup::PopupManager},
};

mod file;
mod mesh;
mod network;
mod slice;
mod thread;
pub use self::{file::*, mesh::*, network::*, slice::*};

type TaskQueue = (
    SyncSender<Box<dyn Task + Send + Sync>>,
    Receiver<Box<dyn Task + Send + Sync>>,
);

// Async operation that can be polled every frame.
pub trait Task {
    /// Returns true if the task has completed.
    fn poll(&mut self, app: &mut TaskApp) -> PollResult;

    fn status(&self) -> Option<TaskStatus<'_>> {
        None
    }
}

pub struct PollResult {
    complete: bool,
    new_tasks: Vec<Box<dyn Task>>,
}

pub struct TaskStatus<'a> {
    pub name: Cow<'a, str>,
    pub details: Option<String>,
    pub progress: f32,
}

pub struct TaskManager {
    /// List of current tasks that get polled every frame.
    tasks: Vec<Box<dyn Task>>,
    /// MPSC channel to add tasks to be polled from the UI from async threads.
    task_queue: TaskQueue,
}

/// A subset of App fields, excluding `tasks`. This allows mutable access to
/// these fields in task callbacks without two mutable references to the
/// TaskManager.
pub struct TaskApp<'a> {
    pub config_dir: &'a mut PathBuf,
    pub panels: &'a mut Panels,
    pub popup: &'a mut PopupManager,
    pub slice_operation: &'a mut Option<SliceOperation>,
    pub state: &'a mut UiState,
    pub config: &'a mut Config,
    pub project: &'a mut Project,
    pub history: &'a mut History,
}

app_ref_type!(TaskManager, tasks);

impl TaskManager {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(16);
        Self {
            tasks: Vec::new(),
            task_queue: (tx, rx),
        }
    }

    pub fn sender(&self) -> SyncSender<Box<dyn Task + Send + Sync>> {
        self.task_queue.0.clone()
    }

    pub fn add(&mut self, task: impl Task + 'static) {
        self.add_boxed(Box::new(task));
    }

    pub fn add_boxed(&mut self, task: Box<dyn Task>) {
        self.tasks.push(task);
    }

    pub fn extend_boxed(&mut self, task: impl IntoIterator<Item = Box<dyn Task>>) {
        self.tasks.extend(task);
    }

    pub fn iter(&self) -> impl Iterator<Item = &Box<dyn Task>> {
        self.tasks.iter()
    }

    pub fn any_with_status(&self) -> bool {
        self.iter().any(|x| x.status().is_some())
    }
}

impl<'a> TaskManagerRef<'a> {
    pub(super) fn poll(&mut self) {
        let this = &mut self.app.tasks;
        while let Ok(pending) = this.task_queue.1.try_recv() {
            this.add_boxed(pending);
        }

        let mut app = TaskApp {
            config_dir: &mut self.app.config_dir,
            panels: &mut self.app.panels,
            popup: &mut self.app.popup,
            slice_operation: &mut self.app.slice_operation,
            state: &mut self.app.state,
            config: &mut self.app.config,
            project: &mut self.app.project,
            history: &mut self.app.history,
        };

        let mut i = 0;
        while i < this.tasks.len() {
            let task = &mut this.tasks[i];
            let result = task.poll(&mut app);
            if result.complete {
                this.tasks.remove(i);
            } else {
                i += 1;
            }

            this.tasks.extend(result.new_tasks);
        }

        // ORSA: Risikokarte für neue Stützen-Stände ohne Karte (im Hintergrund)
        this.tasks.extend(stale_risk_checks(app.project));
    }
}

impl PollResult {
    pub fn from_bool(complete: bool) -> Self {
        Self {
            complete,
            new_tasks: Vec::new(),
        }
    }

    pub fn pending() -> Self {
        Self::from_bool(false)
    }

    pub fn complete() -> Self {
        Self::from_bool(true)
    }

    pub fn and(mut self, other: Self) -> Self {
        self.complete &= other.complete;
        self.new_tasks.extend(other.new_tasks);
        self
    }

    pub fn with_task(mut self, task: impl Task + 'static) -> Self {
        self.new_tasks.push(Box::new(task));
        self
    }

    pub fn with_tasks(mut self, task: Vec<Box<dyn Task>>) -> Self {
        self.new_tasks.extend(task);
        self
    }
}

/// Tests: Aufgaben samt Folgeaufgaben (und Risikoprüfungen) bis zum Ende abarbeiten, wie die App
/// es Frame für Frame tut – mit leerer übriger App.
#[cfg(test)]
pub fn run_tasks(project: &mut Project, history: &mut History, state: &mut UiState, mut tasks: Vec<Box<dyn Task>>) {
    let (mut config_dir, mut panels, mut popup) = (PathBuf::new(), Panels::default(), PopupManager::default());
    let (mut slice_operation, mut config) = (None, Config::default());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    tasks.extend(stale_risk_checks(project));
    while !tasks.is_empty() {
        let mut app = TaskApp {
            config_dir: &mut config_dir,
            panels: &mut panels,
            popup: &mut popup,
            slice_operation: &mut slice_operation,
            state: &mut *state,
            config: &mut config,
            project: &mut *project,
            history: &mut *history,
        };
        let mut i = 0;
        while i < tasks.len() {
            let result = tasks[i].poll(&mut app);
            if result.complete {
                tasks.remove(i);
            } else {
                i += 1;
            }
            tasks.extend(result.new_tasks);
        }
        tasks.extend(stale_risk_checks(app.project));
        assert!(std::time::Instant::now() < deadline, "Aufgaben enden nicht");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
