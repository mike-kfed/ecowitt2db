use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use axum::{
    Router,
    extract::{Form, State},
    routing::post,
};
use futures::prelude::*;
use influxdb2::{Client, models::DataPoint};
use serde::Deserialize;
use sqlx::{PgPool, postgres::PgPoolOptions};

mod config;

struct AppState {
    config: config::Config,
    pool: PgPool,
}

/// Incoming form data from the Ecowitt compatible device.
/// Field names must match weather stations output.
#[derive(Deserialize, Debug)]
#[allow(dead_code, reason = "some station data is static")]
struct EcowittPayload {
    // Station data
    freq: String,
    #[serde(rename = "PASSKEY")]
    passkey: String, // The device's MD5 hashed passkey
    stationtype: String,
    model: String,
    runtime: u64,
    wh65batt: u8, // battery status (apparently, 0 = OK, 1 = low)
    heap: i32,    // TODO figure out?
    dateutc: String,
    interval: u32,

    // Weather data
    tempf: f64,        // Outdoor Temperature (Fahrenheit)
    humidity: i32,     // Outdoor Humidity (%)
    tempinf: f64,      // Indoor Temperature (Fahrenheit)
    humidityin: i32,   // Indoor Humidity (%)
    windspeedmph: f64, // Wind Speed (miles/h)
    windgustmph: f64,
    winddir: u16,        // Wind Direction (0-360°)
    baromabsin: f64,     // Absolute Pressure (inHg)
    baromrelin: f64,     // Relative Pressure (inHg)
    solarradiation: f64, // Solar Radiation (W/m²)
    uv: i32,             // UV Index
    vpd: f64,            // vapor pressure deficit (kPa)

    rainratein: f64, // Rain Rate (in/hr)
    eventrainin: f64,
    totalrainin: f64,
    hourlyrainin: f64,
    dailyrainin: f64, // Daily Rain (in)
    weeklyrainin: f64,
    monthlyrainin: f64,
    yearlyrainin: f64,
}

#[derive(Debug)]
#[allow(dead_code, reason = "absolute pressure is not meaningful")]
struct MetricWeather {
    temp_outdoors: f64,
    humidity_outdoors: i32,
    temp_indoors: f64,
    humidity_indoors: i32,
    windspeed: f64,
    windgust: f64,
    winddir: u16,
    pressure_abs: f64, // inches of mercury
    pressure_rel: f64,
    rain: Rain,
    solarradiation: f64,
    uv: i32,
    vpd: f64,
}

#[derive(Debug)]
#[allow(dead_code, reason = "aggregate rain info can be computed")]
struct Rain {
    rainrate: f64,
    eventrain: f64,
    totalrain: f64,
    hourlyrain: f64,
    dailyrain: f64,
    weeklyrain: f64,
    monthlyrain: f64,
    yearlyrain: f64,
}

impl From<EcowittPayload> for MetricWeather {
    fn from(e: EcowittPayload) -> Self {
        let rain = Rain {
            rainrate: e.rainratein * 25.4, // inch to mm
            dailyrain: e.dailyrainin * 25.4,
            eventrain: e.eventrainin * 25.4,
            totalrain: e.totalrainin * 25.4,
            hourlyrain: e.hourlyrainin * 25.4,
            weeklyrain: e.weeklyrainin * 25.4,
            monthlyrain: e.monthlyrainin * 25.4,
            yearlyrain: e.yearlyrainin * 25.4,
        };
        Self {
            temp_outdoors: fahrenheit_to_celsius(e.tempf),
            humidity_outdoors: e.humidity,
            temp_indoors: fahrenheit_to_celsius(e.tempinf),
            humidity_indoors: e.humidityin,
            windspeed: e.windspeedmph * 1.60934, // mph to kph
            windgust: e.windgustmph * 1.60934,   // mph to kph
            winddir: e.winddir,
            rain,
            pressure_abs: e.baromabsin * 33.863889532611, // inches of mercury to hPa
            pressure_rel: e.baromrelin * 33.863889532611, // inches of mercury to hPa
            solarradiation: e.solarradiation,             // W/m^3
            uv: e.uv,
            vpd: e.vpd,
        }
    }
}

fn fahrenheit_to_celsius(fahrenheit: f64) -> f64 {
    (fahrenheit - 32.0) * 5.0 / 9.0
}

async fn handle_ecowitt_data(
    State(state): State<Arc<AppState>>,
    Form(payload): Form<EcowittPayload>,
) -> String {
    let battery_ok = payload.wh65batt == 0;
    let data: MetricWeather = payload.into();

    let mut r = "ERROR".to_string();
    if let Some(ref influxdb) = state.config.influxdb {
        let bucket = influxdb.bucket.as_str();
        let client = Client::new(
            influxdb.host.as_str(),
            influxdb.org.as_str(),
            influxdb.token.as_str(),
        );

        let points = [
            DataPoint::builder("outdoor")
                .field("temperature", data.temp_outdoors)
                .field("humidity", i64::from(data.humidity_outdoors))
                .field("windspeed", data.windspeed)
                .field("windgust", data.windgust)
                .field("winddir", i64::from(data.winddir))
                .field("rainrate", data.rain.rainrate)
                .field("pressure", data.pressure_rel)
                .field("solarradiation", data.solarradiation)
                .field("uv", i64::from(data.uv))
                .field("vpd", data.vpd)
                .build()
                .unwrap(),
            DataPoint::builder("indoor")
                .field("temperature", data.temp_indoors)
                .field("humidity", i64::from(data.humidity_indoors))
                .build()
                .unwrap(),
            DataPoint::builder("station")
                .field("battery_ok", battery_ok)
                .build()
                .unwrap(),
        ];

        r = match client.write(bucket, stream::iter(points)).await {
            Ok(_) => "OK".to_string(),
            Err(e) => {
                eprintln!("{e:?}");
                "ERROR".to_string()
            }
        };
    }
    if state.config.postgresdb.is_some() {
        if let Err(e) = insert_indoor(&state.pool, &data).await {
            eprintln!("indoor {e:?}");
            return "ERROR".to_string();
        }
        if let Err(e) = insert_outdoor(&state.pool, &data).await {
            eprintln!("outdoor {e:?}");
            return "ERROR".to_string();
        }
        if let Err(e) = insert_battery(&state.pool, battery_ok).await {
            eprintln!("outdoor {e:?}");
            return "ERROR".to_string();
        }
        return "OK".to_string();
    }
    eprintln!("Neither InfluxDB nor PostgreSQL config found");
    r
}

/// Connect to PostgreSQL, retrying with exponential back-off (capped at 10s
/// between attempts) when the database is not yet available. Gives up after
/// 2 minutes of trying.
async fn connect_with_backoff(uri: &str) -> anyhow::Result<PgPool> {
    const MAX_ELAPSED: Duration = Duration::from_secs(120);
    const MAX_BACKOFF: Duration = Duration::from_secs(10);

    let start = Instant::now();
    let mut backoff = Duration::from_millis(500);
    loop {
        match PgPoolOptions::new()
            .max_connections(5)
            .connect(uri)
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(e) => {
                let elapsed = start.elapsed();
                if elapsed + backoff >= MAX_ELAPSED {
                    return Err(e)
                        .context("Failed to connect to PostgreSQL within 2 minutes");
                }
                eprintln!(
                    "PostgreSQL not available ({e}); retrying in {:.1}s",
                    backoff.as_secs_f64()
                );
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = config::Config::new("ecowitt2db.toml")?;
    assert!(config.influxdb.is_some() || config.postgresdb.is_some());

    let uri = config
        .postgresdb
        .as_ref()
        .map(|postgres| postgres.uri.to_string())
        .unwrap_or_else(|| "pgsql:///weather".to_string());
    let pool = connect_with_backoff(&uri).await?;
    let app_state = Arc::new(AppState { config, pool });
    let app = Router::new()
        .route("/data/report", post(handle_ecowitt_data))
        .route("/data/report/", post(handle_ecowitt_data))
        .with_state(app_state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], app_state.config.listen_port));
    println!("listening on {addr}");

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
    Ok(())
}

async fn insert_indoor(pool: &PgPool, data: &MetricWeather) -> anyhow::Result<u64> {
    // Build a multi-row VALUES clause for efficiency.
    let result = sqlx::query(
        "INSERT INTO indoor (
            log_date, temperature, humidity)
            values
            (NOW(), $1, $2) ",
    )
    .bind(data.temp_indoors * 10.0)
    .bind(data.humidity_indoors)
    .execute(pool)
    .await?;

    Ok(result.rows_affected())
}

async fn insert_outdoor(pool: &PgPool, data: &MetricWeather) -> anyhow::Result<u64> {
    // Build a multi-row VALUES clause for efficiency.
    let result = sqlx::query(
        "INSERT INTO outdoor (
            log_date, temperature, humidity, windspeed, windgust, winddir,
            pressure, rainrate, solarradiation, uv, vpd
        ) values
        (NOW(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(data.temp_outdoors * 10.)
    .bind(data.humidity_outdoors)
    .bind(data.windspeed * 10.)
    .bind(data.windgust * 10.)
    .bind(i16::try_from(data.winddir)?)
    .bind(data.pressure_rel * 10.)
    .bind(data.rain.rainrate * 10.)
    .bind(data.solarradiation * 10.)
    .bind(data.uv)
    .bind(data.vpd * 10.)
    .execute(pool)
    .await?;

    Ok(result.rows_affected())
}

async fn insert_battery(pool: &PgPool, battery_ok: bool) -> anyhow::Result<u64> {
    let result = sqlx::query(
        "INSERT INTO battery (
            log_date, is_ok)
    SELECT NOW(), $1
    WHERE NOT EXISTS (
        SELECT 1
        FROM battery
        ORDER BY log_date DESC
        LIMIT 1
        OFFSET 0
    )
    OR (
        SELECT is_ok
        FROM battery
        ORDER BY log_date DESC
        LIMIT 1
    ) IS DISTINCT FROM $1;
             ",
    )
    .bind(battery_ok)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
