//! Shared Tokio runtime for ashpd/zbus calls made from synchronous code.

use std::sync::LazyLock;

use tokio::runtime::{Builder, Runtime};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    Builder::new_multi_thread()
        .enable_all()
        .thread_name("zcap-async")
        .build()
        .expect("build zcap tokio runtime")
});

pub fn block_on<F: Future>(future: F) -> F::Output {
    RUNTIME.block_on(future)
}

#[cfg(test)]
mod tests {
    #[test]
    fn block_on_drives_a_future() {
        assert_eq!(super::block_on(async { 42 }), 42);
    }
}
