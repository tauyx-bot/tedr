use super::*;
impl Core {
    pub(super) async fn project(&self, machine: &str, action: Action) -> Result<V> {
        let Action::Project {
            op,
            cwd,
            name,
            pinned,
            collapsed,
        } = action
        else {
            bail!("项目请求无效")
        };
        let raw = cwd.trim();
        ensure!(!raw.is_empty(), "请选择目录");
        let path = if machine == "local" && op == "add" {
            ensure!(tokio::fs::metadata(raw).await?.is_dir(), "目录不可用");
            let dir = tokio::fs::canonicalize(raw).await?;
            let path = dir.to_string_lossy();
            if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{unc}")
            } else {
                path.trim_start_matches(r"\\?\").to_string()
            }
        } else {
            raw.to_string()
        };
        if op == "browse" {
            let mut dirs = tokio::fs::read_dir(&path).await?;
            let mut paths = vec![];
            while let Some(e) = dirs.next_entry().await? {
                if e.file_type().await?.is_dir() {
                    paths.push(e.path());
                }
            }
            paths.sort();
            return Ok(json!({"ok":true,"type":"directories","paths":paths}));
        }
        let _guard = self.project_lock.lock().await;
        let mut projects = self.state.read().unwrap().projects.clone();
        let pos = projects.iter().position(|p| {
            p.machine == machine
                && (p.path == path
                    || machine == "local" && cfg!(windows) && p.path.eq_ignore_ascii_case(&path))
        });
        let mut actual = path.clone();
        if let Some(i) = pos {
            actual = projects[i].path.clone();
            if op == "remove" {
                projects.remove(i);
            } else if op == "add" {
                projects[i].collapsed = false;
            } else {
                if let Some(v) = pinned {
                    projects[i].favorite = v;
                }
                if let Some(v) = collapsed {
                    projects[i].collapsed = v;
                }
                if let Some(v) = name {
                    projects[i].name = v;
                }
            }
        } else {
            ensure!(op == "add", "找不到项目");
            let name = name.as_deref().unwrap_or_default().trim();
            let name = if name.is_empty() {
                path.trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&path)
            } else {
                name
            };
            projects.push(tedr_protocol::drafts::Project {
                machine: machine.into(),
                path: path.clone(),
                name: name.into(),
                ..Default::default()
            });
        }
        self.db.put("desktop", "projects", &json!(projects)).await?;
        self.state.write().unwrap().projects = projects.clone();
        self.publish(json!({"type":"patch","sessions":[],"projects":projects}));
        Ok(json!({"ok":true,"type":"project","path":actual}))
    }
}
