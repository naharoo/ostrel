use std::time::Duration;

use ostrel_backend::Result;
use ostrel_backend::types::SamplerLease;
use ostrel_values::NodeId;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, parse_stored, unexpected};
use crate::ttl::{beyond_range, ttl_micros};

impl PostgresBackend {
    pub(crate) async fn take_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        let micros = ttl_micros(ttl, "acquire_sampler")?;
        let rows = self
            .mutate(
                "acquire_sampler",
                &[(&node.to_string(), Type::TEXT), (&micros, Type::INT8)],
            )
            .await?;
        let row = only_row(&rows, "acquire_sampler")?;
        match column::<String>(row, 0)?.as_str() {
            "held" => Ok(SamplerLease::Held),
            "held_by" => {
                let holder: String = column(row, 1)?;
                Ok(SamplerLease::HeldBy(parse_stored(
                    &holder,
                    "acquire_sampler",
                )?))
            }
            "beyond_time_range" => Err(beyond_range(column(row, 2)?, ttl)?),
            _ => Err(unexpected("acquire_sampler", "a known outcome")),
        }
    }

    pub(crate) async fn give_up_sampler(&self, node: &NodeId) -> Result<()> {
        self.mutate("release_sampler", &[(&node.to_string(), Type::TEXT)])
            .await
            .map(drop)
    }
}
