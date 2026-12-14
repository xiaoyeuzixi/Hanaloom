//! 单聊建队与用户确认制作共用同一默认项目目录和排重规则。
use crate::{AppError, extension_path_valid};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn default_projects_root(home: &Path) -> Result<PathBuf, AppError> {
    let error = |_| {
        AppError::new(
            "project_root",
            "无法访问用户目录下的 Hanaloom/Projects，请检查目录权限。",
        )
    };
    let mut root = home.canonicalize().map_err(error)?;
    for part in ["Hanaloom", "Projects"] {
        root.push(part);
        match fs::create_dir(&root) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(error(e)),
        }
        if !root.is_dir() || root.canonicalize().map_err(error)? != root {
            return Err(AppError::new(
                "project_scope",
                "默认项目目录已被重定向，未创建项目。",
            ));
        }
    }
    Ok(root)
}

pub fn new_task_folder(root: &Path, title: &str) -> Result<PathBuf, AppError> {
    let name: String = title
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c))
        .take(48)
        .collect();
    let name = name.trim_matches([' ', '.']);
    let name = if extension_path_valid(name) {
        name
    } else {
        "Hanaloom 项目"
    };
    // 创建本身是排他的。同名任务分开存放，不接管已有目录。
    for n in 1.. {
        let path = root.join(if n == 1 {
            name.to_owned()
        } else {
            format!("{name} ({n})")
        });
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => {
                return Err(AppError::new(
                    "project_create",
                    "无法在默认目录中新建项目，请检查磁盘和目录权限。",
                ));
            }
        }
    }
    unreachable!()
}
