//! 工作区只在用户选定的目录中调用 Git，不创建临时分支或工作树。
use crate::AppError;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub(super) fn error(message: &str) -> AppError {
    AppError::new("git_workspace", message)
}

pub(super) fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn canonical(path: &Path) -> Result<PathBuf, AppError> {
    fs::canonicalize(path).map_err(|_| error("Git 项目已移动或不可访问，请核对原目录。"))
}

pub(super) struct Repo<'a>(pub &'a Path);

impl Repo<'_> {
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        // 不继承启动程序所在仓库的索引或对象目录，所有配置只影响当前子进程。
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
        ] {
            cmd.env_remove(key);
        }
        cmd.current_dir(self.0)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("LC_ALL", "C")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .args([
                "--no-optional-locks",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.quotePath=false",
                "-c",
                "submodule.recurse=false",
            ])
            .args(args);
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Result<Output, AppError> {
        self.command(args)
            .output()
            .map_err(|_| error("无法运行 Git，请检查本机 Git 和项目目录。"))
    }

    /// 上层仓库可能忽略用户明确打开的整个项目。此时 Git 无法枚举目录内的基线。
    pub fn ignores_root(&self) -> Result<bool, AppError> {
        if self.0.join(".git").exists() {
            return Ok(false);
        }
        // check-ignore 拒绝 literal 模式。参数固定为当前目录，不接受外部路径。
        let output = self
            .command(&["check-ignore", "-q", "--", "."])
            .env_remove("GIT_LITERAL_PATHSPECS")
            .output()
            .map_err(|_| error("无法检查项目所在目录。"))?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(error("无法核对项目的 Git 忽略规则。")),
        }
    }

    /// 不让侧栏读取超大差异时占满内存，截断后立即回收只读子进程。
    pub(super) fn read_limited(
        &self,
        args: &[&str],
        limit: usize,
    ) -> Result<(Vec<u8>, bool), AppError> {
        let failed = || error("无法读取 Git 状态或差异，请刷新后重试。");
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| failed())?;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .ok_or_else(failed)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes);
        let truncated = bytes.len() > limit;
        if truncated || read.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| failed())?;
        read.map_err(|_| failed())?;
        if !truncated && !status.success() {
            return Err(failed());
        }
        bytes.truncate(limit);
        Ok((bytes, truncated))
    }

    pub fn require(&self, args: &[&str], message: &str) -> Result<Vec<u8>, AppError> {
        let output = self.run(args)?;
        if !output.status.success() {
            return Err(error(message));
        }
        Ok(output.stdout)
    }

    pub fn text(&self, args: &[&str], message: &str) -> Result<String, AppError> {
        String::from_utf8(self.require(args, message)?)
            .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
            .map_err(|_| error("Git 返回的路径不是有效的 Unicode。"))
    }

    pub fn revision(&self, name: &str) -> Result<Option<String>, AppError> {
        let result = self.run(&["rev-parse", "--verify", "--quiet", name])?;
        if result.status.code() == Some(1) {
            return Ok(None);
        }
        let value = String::from_utf8_lossy(&result.stdout).trim().to_owned();
        if result.status.success() && oid(&value) {
            Ok(Some(value))
        } else {
            Err(error("无法核对项目的 Git 提交。"))
        }
    }

    pub fn head(&self) -> Result<String, AppError> {
        self.revision("HEAD^{commit}")?
            .ok_or_else(|| error("项目需要至少一个已提交的 Git 版本。"))
    }

    pub fn root(&self) -> Result<(), AppError> {
        let message = "请打开具有提交记录的 Git 仓库根目录。";
        let top = self.text(&["rev-parse", "--show-toplevel"], message)?;
        if canonical(Path::new(&top))? != canonical(self.0)? {
            return Err(error(message));
        }
        Ok(())
    }
}
