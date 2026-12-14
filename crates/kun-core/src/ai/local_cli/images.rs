use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use base64::Engine;
use tempfile::TempDir;

use super::super::{Attachment, ai_error};
use crate::CoreError;

const IMAGE_LIMIT: usize = 5 * 1024 * 1024;

/// Own the directory until the child exits. Dropping the future also releases the files.
pub(super) struct LocalImages {
    pub paths: Vec<PathBuf>,
    _directory: TempDir,
}

impl LocalImages {
    pub fn write(attachments: Vec<Attachment>) -> Result<Self, CoreError> {
        if attachments.len() > 4 {
            return Err(ai_error("每次最多可添加 4 张图片。"));
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix("kunterminal-ai-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().map_err(image_error)?;
        let mut paths = Vec::with_capacity(attachments.len());
        for (index, attachment) in attachments.into_iter().enumerate() {
            let (header, payload) = attachment
                .data_url
                .split_once(',')
                .ok_or_else(|| ai_error("图片数据格式无效。"))?;
            let extension = match header {
                "data:image/png;base64" => "png",
                "data:image/jpeg;base64" => "jpg",
                "data:image/gif;base64" => "gif",
                "data:image/webp;base64" => "webp",
                _ => return Err(ai_error("请选择 PNG、JPEG、GIF 或 WebP 图片。")),
            };
            if payload.len() > IMAGE_LIMIT.div_ceil(3) * 4 {
                return Err(ai_error("单张图片不能超过 5 MiB。"));
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .map_err(|_| ai_error("图片数据解码失败。"))?;
            if data.is_empty() || data.len() > IMAGE_LIMIT {
                return Err(ai_error("图片为空或超过 5 MiB。"));
            }
            let path = directory.path().join(format!("image-{index}.{extension}"));
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .open(&path)
                .and_then(|mut f| f.write_all(&data))
                .map_err(image_error)?;
            paths.push(path);
        }
        Ok(Self {
            paths,
            _directory: directory,
        })
    }
}

fn image_error(error: std::io::Error) -> CoreError {
    ai_error(format!("写入临时图片失败：{error}"))
}
