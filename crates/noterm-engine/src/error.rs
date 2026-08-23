//! 引擎错误类型

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("项目不存在: {0}")]
    NotFound(String),

    /// 调用方自带 id 新增时撞上已有项目（HTTP 层映射 409，区别于 NotFound 的 404）
    #[error("项目 id 已存在: {0}")]
    IdExists(String),

    #[error("服务已在运行")]
    AlreadyRunning,

    #[error("服务未在运行")]
    NotRunning,

    #[error("服务正在启动中，请稍候")]
    Starting,

    #[error("启动失败: {0}")]
    Spawn(String),

    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("配置解析错误: {0}")]
    Json(#[from] serde_json::Error),
}

pub type EngineResult<T> = Result<T, EngineError>;
