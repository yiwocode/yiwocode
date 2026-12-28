//! Native file viewer for an explicit project selection. No prompt, tools,
//! session transcript or reply data beyond checked workspace references.
use super::{
    AsyncReadExt, AsyncWriteExt, BufReader, Choice, ClaudeError, Duration, Error, Path, Purpose,
    Result, Value, Workspace, control, json, process, supervisor, timeout,
};
use crate::application::login::{
    composer::{Picker, PickerResult, Reference},
    projects::Error as RequestError,
};
use std::sync::Arc;
use tokio::sync::Semaphore;
use yiwocode_protocol::native::listing::Lookup;

struct Viewer {
    workspace: Arc<Workspace>,
    binding: String,
    model: String,
}
pub(crate) fn picker(workspace: Arc<Workspace>, binding: String, model: String) -> Box<dyn Picker> {
    Box::new(Viewer {
        workspace,
        binding,
        model,
    })
}

fn rejected(error: Error) -> RequestError {
    match error {
        Error::Busy | Error::Timeout(_) => RequestError::Busy,
        Error::Identity => RequestError::Expired,
        Error::Io(e) => RequestError::Directory(e),
        _ => RequestError::Unsupported,
    }
}

impl Viewer {
    fn directory(&self) -> Result<std::path::PathBuf> {
        self.workspace.verify_checkout()?;
        Ok(self
            .workspace
            .parent
            .coding_path(&self.workspace.root, &self.workspace.identity)?)
    }

    async fn request<T>(
        &self,
        request: Value,
        project: impl FnOnce(&Path, &Value) -> Result<T>,
    ) -> Result<T> {
        static SLOTS: Semaphore = Semaphore::const_new(2);
        let model = process::model()
            .filter(|m| *m == self.model)
            .ok_or(Error::Identity)?;
        process::session(&self.binding)?;
        let (mut cmd, permit) = process::verified(&SLOTS).await?;
        let empty = Choice::ToolSet(Vec::new());
        process::configure(
            &mut cmd,
            Purpose::Conversation { resume: false },
            model,
            false,
            Some(&empty),
        );
        let binding = process::binding()?;
        let session = process::session(&binding)?;
        let root = self.directory()?;
        cmd.current_dir(&root)
            .args(["--no-session-persistence", "--session-id", session]);
        let mut child = supervisor::Owned::launch(cmd, permit).await?;
        control::inspect(
            &mut child,
            model,
            "default",
            None,
            Lookup::Basic,
            None,
            control::Mode {
                session,
                subscribe: true,
                prior: None,
                compact: false,
                host: None,
            },
        )
        .await?;
        if self.directory()? != root {
            return Err(Error::Identity);
        }
        let frame = json!({"type":"control_request","request_id":"picker","request":request});
        let mut data = serde_json::to_vec(&frame).map_err(ClaudeError::from)?;
        data.push(b'\n');
        child
            .input
            .as_mut()
            .ok_or(Error::Identity)?
            .write_all(&data)
            .await?;
        let mut output = BufReader::new(&mut child.output);
        let response = control::receive(&mut output).await?;
        let projected = project(&root, control::response(&response, "picker")?)?;
        child.input.take();
        if output.read(&mut [0; 1]).await? != 0 {
            return Err(Error::Identity);
        }
        drop(child.guard.wait().await?);
        if self.directory()? != root {
            return Err(Error::Identity);
        }
        Ok(projected)
    }
}

fn suggestions(root: &Path, v: &Value) -> Result<Vec<String>> {
    if v["cwd"].as_str().map(Path::new) != Some(root) {
        return Err(Error::Identity);
    }
    v["suggestions"]
        .as_array()
        .ok_or(Error::Identity)?
        .iter()
        .take(32)
        .map(|item| {
            item["path"]
                .as_str()
                .map(str::to_owned)
                .ok_or(Error::Identity)
        })
        .collect()
}

fn same(root: &Path, path: &str, expected: &[u8], v: &Value) -> bool {
    v["absPath"]
        .as_str()
        .is_some_and(|p| root.join(path).as_os_str() == std::ffi::OsStr::new(p))
        && v["requested_path"] == path
        && v["lossy"] == false
        && v.get("truncated").is_none_or(|t| t == false)
        && v.get("encoding").is_none()
        && v["contents"]
            .as_str()
            .is_some_and(|text| text.as_bytes() == expected)
}

impl Picker for Viewer {
    fn suggest<'a>(&'a self, query: &'a str) -> PickerResult<'a, Vec<String>> {
        Box::pin(async move {
            let task = self.request(
                json!({"subtype":"file_suggestions","query":query}),
                suggestions,
            );
            timeout(Duration::from_secs(8), task)
                .await
                .map_err(|_| RequestError::Busy)?
                .map_err(rejected)
        })
    }
    fn verify<'a>(&'a self, file: &'a Reference) -> PickerResult<'a, ()> {
        Box::pin(async move {
            let bytes = file.file.object.content();
            let request = json!({"subtype":"read_file","path":file.path,"encoding":"utf-8","max_bytes":bytes.len()+1});
            let task = self.request(request, |root, data| {
                if same(root, &file.path, bytes, data) {
                    Ok(())
                } else {
                    Err(Error::Identity)
                }
            });
            timeout(Duration::from_secs(8), task)
                .await
                .map_err(|_| RequestError::Busy)?
                .map_err(rejected)
        })
    }
}

#[test]
fn claude_file_viewer_checks_exact_text_under_the_same_root() {
    let root = Path::new("atlas");
    let path = "src/file";
    let answer =
        json!({"contents":"hello","requested_path":path,"lossy":false,"absPath":root.join(path)});
    assert!(same(root, path, b"hello", &answer));
    for (key, value) in [
        ("lossy", json!(true)),
        ("absPath", json!("file")),
        ("requested_path", json!("other")),
        ("contents", json!("hello!")),
        ("truncated", json!(true)),
        ("encoding", json!("base64")),
    ] {
        let mut bad = answer.clone();
        bad[key] = value;
        assert!(!same(root, path, b"hello", &bad));
    }
    assert!(suggestions(root, &json!({"cwd":"other","suggestions":[]})).is_err());
}
