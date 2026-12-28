use super::*;
use std::path::PathBuf;

#[cfg(test)]
mod tests {
    use super::Controls;
    #[test]
    fn attachments_are_scoped_and_use_only_uploaded_paths() {
        let mut c = Controls::default();
        let first = ("machine".into(), "new:/one".into());
        let second = ("machine".into(), "new:/two".into());
        c.add_file(&first, "local.png".into(), "/remote/a b.png".into());
        c.add_file(&first, "file.txt".into(), "/remote/a b.txt".into());
        assert_eq!(c.images(&first).len(), 1);
        assert_eq!(c.with_files(&first, "draft"), "draft\n/remote/a b.txt");
        assert_eq!(c.with_files(&second, "draft"), "draft");
        assert_eq!(c.with_files(&first, ""), "/remote/a b.txt");
    }
}

pub(super) struct Attachment {
    pub path: PathBuf,
    pub target: String,
}
impl Attachment {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn photo(&self) -> bool {
        self.path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "jpg" | "jpeg" | "png" | "webp" | "gif"
                )
            })
    }
}
impl Controls {
    pub(super) fn images(&self, key: &DraftKey) -> Vec<(PathBuf, String)> {
        self.files
            .get(key)
            .into_iter()
            .flatten()
            .filter(|f| f.photo())
            .map(|f| (f.path.clone(), f.target.clone()))
            .collect()
    }
    pub(super) fn with_files(&self, key: &DraftKey, text: &str) -> String {
        let mut result = text.to_owned();
        if let Some(files) = self.files.get(key) {
            for file in files {
                if file.photo() {
                    continue;
                }
                if !result.is_empty() && !result.ends_with('\n') {
                    result.push('\n');
                }
                result.push_str(&file.target);
            }
        }
        result
    }
    fn add_file(&mut self, key: &DraftKey, path: PathBuf, target: String) {
        if target.is_empty() || target.contains(['\0', '\n', '\r']) {
            self.notice(key, "附件路径无效".into());
            return;
        }
        if self.files.len() >= 64 && !self.files.contains_key(key) {
            self.notice(key, "附件列表已满".into());
            return;
        }
        let files = self.files.entry(key.clone()).or_default();
        if files.len() < 10 && !files.iter().any(|f| f.target == target) {
            files.push(Attachment { path, target });
        }
    }
}
impl Desk {
    pub(super) fn can_attach(&self, key: &DraftKey) -> bool {
        if !self.can_chat() {
            return false;
        }
        if self.is_home() {
            online(&self.state, &key.0)
        } else {
            allowed(&self.state, key, "put")
        }
    }
    pub(super) fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.composer_key() else {
            return;
        };
        if !self.can_attach(&key) || self.controls.busy(&key) {
            return;
        }
        self.controls.menu = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("添加附件".into()),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            for path in paths {
                let Ok(Some(rx)) = this.update(cx, |desk, cx| {
                    if desk.composer_key().as_ref() != Some(&key)
                        || !desk.can_attach(&key)
                        || desk.controls.busy(&key)
                    {
                        return None;
                    }
                    if desk
                        .controls
                        .files
                        .get(&key)
                        .is_some_and(|items| items.len() >= 10)
                    {
                        desk.controls.notice(&key, "一次最多添加 10 个附件".into());
                        cx.notify();
                        return None;
                    }
                    desk.warm_agent(cx);
                    if desk.is_home()
                        && desk
                            .state
                            .data
                            .machines
                            .first()
                            .is_some_and(|m| m.id == key.0)
                    {
                        if !path.is_file() {
                            desk.controls.notice(&key, "附件不可用".into());
                            cx.notify();
                            return None;
                        }
                        if let Some(target) = path.to_str() {
                            desk.controls.add_file(&key, path.clone(), target.into());
                        }
                        cx.notify();
                        return Some(None);
                    }
                    desk.controls.pending.insert(key.clone());
                    desk.controls.notice(&key, "正在上传…".into());
                    cx.notify();
                    Some(Some(submit(
                        &key.0,
                        (!desk.is_home()).then_some(key.1.as_str()),
                        Action::Put { path: path.clone() },
                    )))
                }) else {
                    break;
                };
                let Some(rx) = rx else { continue };
                let reply = receive(rx, cx).await;
                if this
                    .update(cx, |desk, cx| {
                        desk.controls.pending.remove(&key);
                        match reply {
                            Reply::Uploaded(target) => {
                                desk.controls.notices.remove(&key);
                                desk.controls.add_file(&key, path, target);
                            }
                            Reply::Failed(e) => {
                                desk.controls.notice(&key, format!("上传失败：{e}"))
                            }
                            _ => desk.controls.notice(&key, "上传未确认".into()),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}
