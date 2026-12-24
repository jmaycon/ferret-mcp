//! What was found and read before: in Postgres, or in memory when no database is given.

use std::{collections::HashMap, sync::Mutex};

use anyhow::Context;
use deadpool_postgres::{Manager, Pool, Runtime};
use tokio_postgres::NoTls;

use crate::{page::Page, search::Found};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS link (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, url text NOT NULL UNIQUE);
    CREATE TABLE IF NOT EXISTS search (key text PRIMARY KEY, found text NOT NULL, at bigint NOT NULL);
    CREATE TABLE IF NOT EXISTS page (link bigint PRIMARY KEY REFERENCES link, page text NOT NULL, at bigint NOT NULL);
    CREATE TABLE IF NOT EXISTS usage (at bigint NOT NULL);
    CREATE INDEX IF NOT EXISTS usage_at ON usage (at);";
/// Any number, the same in every process: one at a time creates the tables or counts a search.
const LOCK: i64 = 0x0046_4552_5245_5431;
/// The memory store forgets everything when it holds this many pages or searches.
const MEMORY: usize = 500;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub hour: i64,
    pub day: i64,
}

#[derive(Default)]
pub struct Memory {
    links: Vec<String>,
    searches: HashMap<String, Found>,
    pages: HashMap<i64, Page>,
    usage: Vec<i64>,
}

pub enum Store {
    Memory(Mutex<Memory>),
    Postgres(Pool),
}

type Result<T> = anyhow::Result<T>;

impl Store {
    pub fn memory() -> Self {
        Self::Memory(Mutex::default())
    }

    /// The connection is not encrypted, so the database should be on this host.
    pub async fn postgres(url: &str) -> Result<Self> {
        Self::connect(url.parse().context("the database address is not valid")?).await
    }

    pub async fn connect(config: tokio_postgres::Config) -> Result<Self> {
        let pool = Pool::builder(Manager::new(config, NoTls))
            .max_size(8)
            .runtime(Runtime::Tokio1)
            .wait_timeout(Some(std::time::Duration::from_secs(10)))
            .create_timeout(Some(std::time::Duration::from_secs(10)))
            .build()?;
        let mut client = pool.get().await.context("cannot reach the database")?;
        let work = client.transaction().await?;
        work.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK]).await?;
        work.batch_execute(SCHEMA).await?;
        work.commit().await?;
        drop(client);
        Ok(Self::Postgres(pool))
    }

    /// A short number for an address; the same address always gets the same number.
    pub async fn link(&self, url: &str) -> Result<i64> {
        match self {
            Self::Memory(memory) => {
                let links = &mut memory.lock().expect("not poisoned").links;
                let at = links.iter().position(|known| known == url).unwrap_or_else(|| {
                    links.push(url.into());
                    links.len() - 1
                });
                Ok(at as i64 + 1)
            }
            Self::Postgres(pool) => {
                let client = pool.get().await?;
                let known = "SELECT id FROM link WHERE url = $1";
                if let Some(row) = client.query_opt(known, &[&url]).await? {
                    return Ok(row.get(0));
                }
                let new = "INSERT INTO link (url) VALUES ($1) ON CONFLICT DO NOTHING RETURNING id";
                if let Some(row) = client.query_opt(new, &[&url]).await? {
                    return Ok(row.get(0));
                }
                Ok(client.query_one(known, &[&url]).await?.get(0)) // another call was faster
            }
        }
    }

    pub async fn url(&self, id: i64) -> Result<Option<String>> {
        match self {
            Self::Memory(memory) => {
                let at = usize::try_from(id).ok().and_then(|id| id.checked_sub(1));
                Ok(at.and_then(|at| memory.lock().expect("not poisoned").links.get(at).cloned()))
            }
            Self::Postgres(pool) => Ok(pool.get().await?.query_opt("SELECT url FROM link WHERE id = $1", &[&id]).await?.map(|row| row.get(0))),
        }
    }

    pub async fn search(&self, key: &str, since: i64) -> Result<Option<Found>> {
        match self {
            Self::Memory(memory) => Ok(memory.lock().expect("not poisoned").searches.get(key).filter(|f| f.at >= since).cloned()),
            Self::Postgres(pool) => {
                let row = pool.get().await?.query_opt("SELECT found FROM search WHERE key = $1 AND at >= $2", &[&key, &since]).await?;
                row.map(|row| Ok(serde_json::from_str(row.get(0))?)).transpose()
            }
        }
    }

    pub async fn save_search(&self, key: &str, found: &Found) -> Result<()> {
        match self {
            Self::Memory(memory) => {
                let searches = &mut memory.lock().expect("not poisoned").searches;
                if searches.len() >= MEMORY {
                    searches.clear();
                }
                searches.insert(key.into(), found.clone());
            }
            Self::Postgres(pool) => {
                let sql = "INSERT INTO search (key, found, at) VALUES ($1, $2, $3) ON CONFLICT (key) DO UPDATE SET found = $2, at = $3";
                pool.get().await?.execute(sql, &[&key, &serde_json::to_string(found)?, &found.at]).await?;
            }
        }
        Ok(())
    }

    pub async fn page(&self, link: i64, since: i64) -> Result<Option<Page>> {
        match self {
            Self::Memory(memory) => Ok(memory.lock().expect("not poisoned").pages.get(&link).filter(|p| p.fetched >= since).cloned()),
            Self::Postgres(pool) => {
                let row = pool.get().await?.query_opt("SELECT page FROM page WHERE link = $1 AND at >= $2", &[&link, &since]).await?;
                row.map(|row| Ok(serde_json::from_str(row.get(0))?)).transpose()
            }
        }
    }

    pub async fn save_page(&self, link: i64, page: &Page) -> Result<()> {
        match self {
            Self::Memory(memory) => {
                let pages = &mut memory.lock().expect("not poisoned").pages;
                if pages.len() >= MEMORY {
                    pages.clear();
                }
                pages.insert(link, page.clone());
            }
            Self::Postgres(pool) => {
                let sql = "INSERT INTO page (link, page, at) VALUES ($1, $2, $3) ON CONFLICT (link) DO UPDATE SET page = $2, at = $3";
                pool.get().await?.execute(sql, &[&link, &serde_json::to_string(page)?, &page.fetched]).await?;
            }
        }
        Ok(())
    }

    /// Count one search that leaves this host. False when a limit is reached; the search must then not be made.
    pub async fn count(&self, limits: Limits, now: i64) -> Result<bool> {
        let (hour, day) = (now - 3600, now - 86400);
        match self {
            Self::Memory(memory) => {
                let usage = &mut memory.lock().expect("not poisoned").usage;
                usage.retain(|&at| at > day);
                let ok = (usage.len() as i64) < limits.day && (usage.iter().filter(|&&at| at > hour).count() as i64) < limits.hour;
                if ok {
                    usage.push(now);
                }
                Ok(ok)
            }
            Self::Postgres(pool) => {
                let mut client = pool.get().await?;
                let work = client.transaction().await?;
                work.execute("SELECT pg_advisory_xact_lock($1)", &[&(LOCK + 1)]).await?;
                work.execute("DELETE FROM usage WHERE at <= $1", &[&day]).await?;
                let row = work.query_one("SELECT count(*), count(*) FILTER (WHERE at > $1) FROM usage", &[&hour]).await?;
                let ok = row.get::<_, i64>(0) < limits.day && row.get::<_, i64>(1) < limits.hour;
                if ok {
                    work.execute("INSERT INTO usage (at) VALUES ($1)", &[&now]).await?;
                }
                work.commit().await?;
                Ok(ok)
            }
        }
    }
}
