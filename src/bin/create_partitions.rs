//! Creates PostgreSQL partitions for KNX data tables.
//!
//! Checks the next 12 months ahead and creates any missing partitions
//! for `knx_messages` and `knx_sensors_float`, starting from 2015-01-01.
//!
//! Set DATABASE_URL env var (e.g. `postgres:///knx`) before running.

use sqlx::postgres::PgPoolOptions;

use ecowitt2db::config;
use ecowitt2db::postgres;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = config::Config::new("ecowitt2db.toml")?;

    let pool = PgPoolOptions::new()
        .connect(&cfg.postgresdb.unwrap().uri)
        .await?;

    let parent_tables = ["outdoor", "indoor"];
    postgres::create_partitions(&pool, 2025, parent_tables.into_iter()).await
}
