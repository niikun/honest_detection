use axum::{
    Router, 
    extract::{State, rejection::StringRejection}, 
    routing::get,
    routing::post
};
use std::sync::{Arc, RwLock};

#[derive(Debug)]
struct TestState {
    num:u32,
}

#[tokio::main]
async fn main() {
    // build our application with a single route
    let test_state = TestState{num:100};
    let test = Arc::new(RwLock::new(test_state));
    let app = Router::new()
            .route("/", get(read_handler))
            .route("/post",post(write_handler))
            .with_state(Arc::clone(&test));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn read_handler(
    State(state):State<Arc<RwLock<TestState>>>
) -> String {
    let mut old_state= state.read().unwrap();
    old_state.num.to_string()
}

async fn write_handler(
    State(state):State<Arc<RwLock<TestState>>>,
) {
    let mut current_state = state.write().unwrap();
    current_state.num += 500u32;
}
