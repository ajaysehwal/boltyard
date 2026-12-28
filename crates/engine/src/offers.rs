//! BOLT 12 offers: like invoices, but anybody can pay them, as often as they like.

use boltyard_core::{Error, Offer, Payment, Result};

use crate::Engine;

impl Engine {
    /// Creates an offer. Without an amount, whoever pays it decides how much.
    pub async fn create_offer(
        &self,
        network: &str,
        node: &str,
        amount_msat: Option<u64>,
        description: &str,
    ) -> Result<Offer> {
        if amount_msat == Some(0) {
            return Err(Error::invalid("an offer cannot ask for 0 sat"));
        }
        let spec = self.store.load(network)?;
        let node = self.node(&spec, node).await?;
        node.create_offer(amount_msat, description).await
    }

    /// What an offer asks for, as read by a node that can pay it.
    pub async fn decode_offer(&self, network: &str, node: &str, bolt12: &str) -> Result<Offer> {
        let spec = self.store.load(network)?;
        let node = self.node(&spec, node).await?;
        node.decode_offer(bolt12.trim()).await
    }

    /// Pays an offer. The amount is needed only for one that leaves it open.
    pub async fn pay_offer(
        &self,
        network: &str,
        node: &str,
        bolt12: &str,
        amount_msat: Option<u64>,
    ) -> Result<Payment> {
        let spec = self.store.load(network)?;
        let payer = self.node(&spec, node).await?;
        let bolt12 = bolt12.trim();
        let offer = payer.decode_offer(bolt12).await?;
        payer
            .pay_offer(bolt12, to_choose(offer.amount_msat, amount_msat)?)
            .await
    }
}

/// The amount that the payer has to choose, if any.
fn to_choose(asked: Option<u64>, chosen: Option<u64>) -> Result<Option<u64>> {
    match (asked, chosen) {
        (None, None | Some(0)) => Err(Error::invalid(
            "this offer leaves the amount open, so choose how much to pay",
        )),
        (Some(asked), Some(chosen)) if asked != chosen => Err(Error::invalid(format!(
            "this offer asks for {} sat, which cannot be changed",
            asked as f64 / 1000.0
        ))),
        (Some(_), _) => Ok(None),
        (None, chosen) => Ok(chosen),
    }
}

#[cfg(test)]
mod tests {
    use super::to_choose;

    #[test]
    fn only_an_open_offer_needs_an_amount() {
        assert_eq!(to_choose(None, Some(5)).unwrap(), Some(5));
        assert_eq!(to_choose(Some(5), None).unwrap(), None);
        assert_eq!(to_choose(Some(5), Some(5)).unwrap(), None);
        for (asked, chosen, words) in [
            (None, None, "choose how much"),
            (None, Some(0), "choose how much"),
            (Some(1500), Some(5), "asks for 1.5 sat"),
        ] {
            let error = to_choose(asked, chosen).unwrap_err().to_string();
            assert!(error.contains(words), "{error}");
        }
    }
}
