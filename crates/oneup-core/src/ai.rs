/// Input must be approved, redacted public metadata. Suggestions require resolver verification.
#[async_trait::async_trait]
pub trait AiEnhancer: Send + Sync {
    async fn suggest_repositories(
        &self,
        name: &str,
        public_hints: &[String],
    ) -> Result<Vec<String>, String>;
    async fn summarize(&self, repository: &str, tag: &str, notes: &str) -> Result<String, String>;
}
