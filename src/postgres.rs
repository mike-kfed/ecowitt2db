//! Postgres helper functions

use anyhow::{Context, Result};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use sqlx::{AssertSqlSafe, PgPool, Row};

pub async fn ensure_schema(pool: &PgPool) -> Result<()> {
    let query = include_str!("schema.sql");
    sqlx::raw_sql(query)
        .execute(pool)
        .await
        .context("Failed to create schema")?;

    println!("Schema verified / created");
    Ok(())
}

pub async fn create_partitions<'a>(
    pool: &sqlx::PgPool,
    start_year: i32,
    parent_tables: impl Iterator<Item = &'a str>,
) -> anyhow::Result<()> {
    let rows = sqlx::query(
        "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public'",
    )
    .fetch_all(pool)
    .await?;

    let tables: Vec<String> = rows
        .into_iter()
        .filter_map(|r| r.try_get::<Option<String>, _>("table_name").ok().flatten())
        .collect();

    let parent_tables: Vec<String> = parent_tables.map(|s| s.to_owned()).collect();
    parent_tables
        .iter()
        .for_each(|t| assert!(tables.contains(t)));

    let three_months = Span::new().months(3);
    let mut qstart = Date::new(i16::try_from(start_year)?, 1, 1)?;
    let qlast = Timestamp::now()
        .to_zoned_datetime(TimeZone::UTC)
        .date()
        .checked_add(Span::new().months(12))?;

    while qstart.checked_add(three_months)? < qlast {
        let qend = qstart.checked_add(three_months)?;

        // Replicates Python's int((month + 2) / 4): yields 0,1,2,3 for Jan,Apr,Jul,Oct
        let quarter = (qstart.month() + 2) / 4;
        let table_postfix = format!("y{}q{}", qstart.year(), quarter);
        println!("{table_postfix} {}", qstart.month());

        for table_name in parent_tables.iter() {
            let partition_name = format!("{}_{}", table_name, table_postfix);
            if !tables.contains(&partition_name) {
                let create_query = format!(
                    "CREATE TABLE {partition_name} PARTITION OF {table_name} FOR VALUES FROM ('{qstart}') TO ('{qend}');"
                );
                println!("{create_query}",);
                sqlx::query(AssertSqlSafe(create_query))
                    .execute(pool)
                    .await?;
            }
        }

        qstart = qend;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_three_months(date: Date) -> std::result::Result<Date, jiff::Error> {
        date.checked_add(Span::new().months(3))
    }

    fn quarter_of(date: Date) -> i8 {
        (date.month() + 2) / 4
    }

    #[test]
    fn add_three_months_walks_quarters_and_year_boundary() {
        let mut date = Date::new(2025, 1, 1).unwrap();
        for expected in [
            Date::new(2025, 4, 1).unwrap(),
            Date::new(2025, 7, 1).unwrap(),
            Date::new(2025, 10, 1).unwrap(),
            Date::new(2026, 1, 1).unwrap(),
        ] {
            date = add_three_months(date).unwrap();
            assert_eq!(date, expected);
        }
    }

    #[test]
    fn quarter_formula_yields_zero_to_three() {
        for (month, expected) in [(1, 0), (4, 1), (7, 2), (10, 3)] {
            assert_eq!(quarter_of(Date::new(2025, month, 1).unwrap()), expected);
        }
    }
}
