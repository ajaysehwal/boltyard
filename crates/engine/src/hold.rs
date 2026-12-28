//! Hold invoices: the receiver decides what happens to a payment after it has arrived.

use std::{future::pending, sync::Arc, time::Duration};

use boltyard_core::{
    Error, HoldInvoice, HoldStatus, Invoice, LightningNode, NetworkSpec, Payment, Result,
};
use futures_util::future::join_all;
use tokio::time::sleep;

use crate::{Engine, RETRY_INTERVAL, answer, lightning_driver, wait_for};

const DECISION_TIMEOUT: Duration = Duration::from_secs(10);

/// Waits until a payment for the invoice is on hold. Leaves every other outcome to the payer.
pub(crate) async fn arrival(receiver: &dyn LightningNode, invoice: HoldInvoice) -> Result<Payment> {
    loop {
        let now = receiver.hold_invoices().await.unwrap_or_default();
        let now = now.iter().find(|i| i.payment_hash == invoice.payment_hash);
        match now.map(|i| i.status) {
            Some(HoldStatus::Held) => {
                return Ok(Payment {
                    payment_hash: invoice.payment_hash,
                    amount_msat: invoice.amount_msat,
                    fee_msat: 0,
                    held: true,
                });
            }
            Some(HoldStatus::Settled | HoldStatus::Canceled) => pending().await,
            _ => sleep(RETRY_INTERVAL).await,
        }
    }
}

/// Waits until an invoice shows the decision that was made about it, which takes LND a moment.
async fn decided(node: &dyn LightningNode, hash: &str) -> Result<()> {
    let shown = wait_for("the invoice to change", DECISION_TIMEOUT, || async {
        let invoices = node.hold_invoices().await?;
        let invoice = invoices.iter().find(|i| i.payment_hash == hash);
        let is_open = |s| matches!(s, HoldStatus::Waiting | HoldStatus::Held);
        Ok((!invoice.is_some_and(|i| is_open(i.status))).then_some(()))
    });
    match shown.await {
        // The node took the decision, and carries it out once the payer's side is back.
        Err(Error::Timeout(_)) => Ok(()),
        result => result,
    }
}

impl Engine {
    pub async fn create_hold_invoice(
        &self,
        network: &str,
        node: &str,
        amount_msat: u64,
        memo: &str,
    ) -> Result<Invoice> {
        let spec = self.store.load(network)?;
        let node = self.node(&spec, node).await?;
        node.create_hold_invoice(amount_msat, memo).await
    }

    /// The latest hold invoices of a node, the newest first.
    pub async fn hold_invoices(&self, network: &str, node: &str) -> Result<Vec<HoldInvoice>> {
        let spec = self.store.load(network)?;
        self.node(&spec, node).await?.hold_invoices().await
    }

    /// Accepts a payment that is on hold.
    pub async fn settle_invoice(&self, network: &str, node: &str, hash: &str) -> Result<()> {
        let spec = self.store.load(network)?;
        let node = self.node(&spec, node).await?;
        node.settle_invoice(hash).await?;
        decided(&*node, hash).await
    }

    /// Sends a payment that is on hold back, or closes an invoice that nobody has paid.
    pub async fn cancel_invoice(&self, network: &str, node: &str, hash: &str) -> Result<()> {
        let spec = self.store.load(network)?;
        let node = self.node(&spec, node).await?;
        node.cancel_invoice(hash).await?;
        decided(&*node, hash).await
    }

    /// The node of this network that issued a hold invoice, if it is one that can still be paid.
    /// The invoice itself does not say what it is.
    pub(crate) async fn find_hold_invoice(
        &self,
        spec: &NetworkSpec,
        bolt11: &str,
    ) -> Option<(Arc<dyn LightningNode>, HoldInvoice)> {
        let holders = spec.lightning_nodes().filter(|n| {
            let driver = lightning_driver(n);
            driver.is_ok_and(|d| d.capabilities(n).hold_invoices)
        });
        let find = holders.map(|n| async move {
            let look = async {
                let node = self.connect(&spec.name, n).await?;
                let invoices = node.hold_invoices().await?;
                Ok((node, invoices))
            };
            // Stopped nodes cannot be paid anyway.
            let (node, invoices) = answer(&n.name, look).await.ok()?;
            let is_same = |i: &HoldInvoice| {
                i.status == HoldStatus::Waiting && i.bolt11.eq_ignore_ascii_case(bolt11)
            };
            Some((node, invoices.into_iter().find(is_same)?))
        });
        join_all(find).await.into_iter().flatten().next()
    }
}
