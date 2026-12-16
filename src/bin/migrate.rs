// Initialize schema without starting HTTP or contacting external providers.
#[path = "../postgres.rs"]
#[allow(dead_code)]
mod postgres;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pool = postgres::from_env()
        .await?
        .ok_or("DATABASE_URL is required")?;
    pool.close().await;
    println!("PostgreSQL migrations applied");
    Ok(())
}
