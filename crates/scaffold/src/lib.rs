//! New Project: what each template writes, and the steps that make the folder a project
//! that runs (environment, packages, the framework's own files, Git, GitHub). No UI here:
//! the dialog is `workspace/new_project_ui.rs` (docs/design/new-project.md).

mod files;
pub mod json_classes;
pub mod requirements;
pub mod setup;
mod steps;
pub mod undeclared;

pub use files::{files, main_file, run_file};
pub use steps::{install_uv, probe, run_step, steps, GitHub, Step, Tools};

use i18n::tr;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Python,
    FastApi,
    Django,
    Flask,
    Cli,
    Library,
    Notebook,
    Empty,
}

impl Template {
    pub const ALL: [Template; 8] =
        [Template::Python, Template::FastApi, Template::Django, Template::Flask, Template::Cli, Template::Library, Template::Notebook, Template::Empty];

    pub fn title(self) -> &'static str {
        match self {
            Template::Python => tr("Pure Python"),
            Template::FastApi => "FastAPI",
            Template::Django => "Django",
            Template::Flask => "Flask",
            Template::Cli => tr("Command Line App"),
            Template::Library => tr("Library"),
            Template::Notebook => tr("Notebook"),
            Template::Empty => tr("Empty Project"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Template::Python => tr("A script with a main function"),
            Template::FastApi => tr("A web API with a test, run by uvicorn"),
            Template::Django => tr("A project from django-admin startproject"),
            Template::Flask => tr("A small web app with a test"),
            Template::Cli => tr("An installable command with argparse and a test"),
            Template::Library => tr("A package in the src layout with a test"),
            Template::Notebook => tr("A Jupyter notebook with its kernel"),
            Template::Empty => tr("A folder and, if you want, an environment"),
        }
    }

    /// The template uses the src layout and a build backend (the package is installed).
    fn packaged(self) -> bool {
        matches!(self, Template::Cli | Template::Library)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packages {
    /// `uv sync` (or `uv venv` without a `pyproject.toml`).
    Uv,
    /// `python -m venv .venv`, then pip.
    Venv,
    /// The files only.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Python {
    /// An interpreter on this machine; `version` is "3.13.1" (empty when unknown).
    Installed { path: PathBuf, version: String },
    /// A version uv gets, downloading it when it is missing: "3.13".
    Uv(String),
}

impl Python {
    /// "3.13".
    pub fn minor(&self) -> Option<String> {
        let v = match self {
            Python::Installed { version, .. } => version,
            Python::Uv(v) => v,
        };
        let mut parts = v.split('.');
        let (major, minor) = (parts.next()?, parts.next()?);
        (major.parse::<u32>().is_ok() && minor.parse::<u32>().is_ok()).then(|| format!("{major}.{minor}"))
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub template: Template,
    /// The folder's name.
    pub name: String,
    /// The folder the project folder goes into.
    pub location: PathBuf,
    pub python: Option<Python>,
    pub packages: Packages,
    pub git: bool,
    /// A GitHub repository: `Some(private)`.
    pub github: Option<bool>,
    /// Django 5.2 LTS instead of the latest.
    pub django_lts: bool,
    /// Notebook: pandas and matplotlib too.
    pub data_packages: bool,
}

impl Options {
    pub fn dir(&self) -> PathBuf {
        self.location.join(self.name.trim())
    }

    /// The Python package: `my-project` → `my_project`.
    pub fn package(&self) -> String {
        package_name(&self.name)
    }

    /// The distribution name in `pyproject.toml`: `My Project` → `my-project`.
    pub fn dist(&self) -> String {
        let mut out = String::new();
        for c in self.name.trim().chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
            } else if !out.ends_with('-') {
                out.push('-');
            }
        }
        let out = out.trim_matches('-');
        if out.is_empty() {
            "project".into()
        } else {
            out.to_string()
        }
    }
}

/// A Python identifier from a folder name: lower case, `_` for anything else, never a
/// leading digit.
pub fn package_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    match out.chars().next() {
        None => "app".into(),
        Some(c) if c.is_ascii_digit() => format!("app_{out}"),
        Some(_) => out,
    }
}

/// Why `name` cannot be created in `location`, or `None`.
pub fn name_problem(name: &str, location: &Path) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some(tr("Enter a name"));
    }
    if !project::folders::valid_new_name(name) {
        return Some(tr("A folder name cannot contain < > : \" / \\ | ? * or end with a dot or a space"));
    }
    if !location.is_absolute() {
        return Some(tr("Enter the full path of the location"));
    }
    if location.join(name).exists() {
        return Some(tr("This folder already exists"));
    }
    None
}

#[cfg(test)]
mod tests;
