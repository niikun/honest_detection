use axum::{
    routing::get,
    Router,
    extract::State
};

struct TestState {
    num:u32,
}

#[tokio::main]
async fn main() {
    // build our application with a single route
    let app = Router::new()
            .route("/", get(handler));

    // run our app with hyper, listening globally on port 3000
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn handler() -> String {
    1.to_string()
}