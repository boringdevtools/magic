//! Derived document status (REF formats/business/status.ts): `derive_invoice_status` and
//! `derive_offer_status`, all of it. Status is never stored.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use std::str::FromStr;

use super::records::{DocEvent, Issued, Payment};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceState {
    Issued,
    Sent,
    PartPaid,
    Paid,
    Overdue,
    Credited,
}

impl InvoiceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Issued => "issued",
            Self::Sent => "sent",
            Self::PartPaid => "part-paid",
            Self::Paid => "paid",
            Self::Overdue => "overdue",
            Self::Credited => "credited",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvoiceStatus {
    pub state: InvoiceState,
    /// Minor units still to pay; never negative.
    pub open: i64,
    pub paid: i64,
    pub credited: i64,
    /// Minor units received or credited beyond the gross; 0 when nothing is overpaid.
    pub overpaid: i64,
}

/// Callers may pass unfiltered lists: other invoices' payments and credit notes are ignored.
pub fn derive_invoice_status(
    invoice: &Issued,
    payments: &[Payment],
    credit_notes: &[Issued],
    events: &[DocEvent],
    today: &str,
) -> InvoiceStatus {
    let gross = invoice.totals.gross;
    let paid: i64 = payments
        .iter()
        .filter(|p| p.invoice == invoice.number)
        .map(|p| p.amount)
        .sum();
    let credited: i64 = credit_notes
        .iter()
        .filter(|c| c.corrects.as_deref() == Some(invoice.number.as_str()))
        .map(|c| c.totals.gross)
        .sum();
    let open = (gross - paid - credited).max(0);
    let overpaid = (paid + credited - gross).max(0);
    let mk = |state| InvoiceStatus {
        state,
        open,
        paid,
        credited,
        overpaid,
    };
    if credited > 0 && credited >= gross {
        return mk(InvoiceState::Credited);
    }
    if open == 0 {
        return mk(InvoiceState::Paid);
    }
    if invoice.due_date.as_deref().is_some_and(|d| d < today) {
        return mk(InvoiceState::Overdue);
    }
    if paid > 0 {
        return mk(InvoiceState::PartPaid);
    }
    let sent = events
        .iter()
        .any(|e| e.doc == invoice.number && (e.type_ == "sent" || e.type_ == "downloaded"));
    mk(if sent {
        InvoiceState::Sent
    } else {
        InvoiceState::Issued
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferStatus {
    Issued,
    Sent,
    Accepted,
    Declined,
    Expired,
    Superseded,
}

/// `Date.parse` as epoch milliseconds; `None` is NaN.
fn instant(at: &str) -> Option<i128> {
    jiff::Timestamp::from_str(at)
        .ok()
        .map(|t| t.as_millisecond() as i128)
}

pub fn derive_offer_status(
    offer: &Issued,
    events: &[DocEvent],
    offers: &[Issued],
    today: &str,
) -> OfferStatus {
    if offers
        .iter()
        .any(|o| o.supersedes.as_deref() == Some(offer.number.as_str()))
    {
        return OfferStatus::Superseded;
    }
    let mine: Vec<&DocEvent> = events.iter().filter(|e| e.doc == offer.number).collect();
    let decision = mine
        .iter()
        .filter(|e| e.type_ == "accepted" || e.type_ == "declined")
        .fold(None::<&DocEvent>, |latest, e| match latest {
            Some(l) if matches!((instant(&l.at), instant(&e.at)), (Some(a), Some(b)) if a > b) => {
                Some(l)
            }
            _ => Some(e),
        });
    if let Some(d) = decision {
        return if d.type_ == "accepted" {
            OfferStatus::Accepted
        } else {
            OfferStatus::Declined
        };
    }
    if offer.valid_until.as_deref().is_some_and(|v| v < today) {
        return OfferStatus::Expired;
    }
    if mine
        .iter()
        .any(|e| e.type_ == "sent" || e.type_ == "downloaded")
    {
        OfferStatus::Sent
    } else {
        OfferStatus::Issued
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::business::records::Totals;
    use crate::formats::business::repo::fixture::fixture_repo;
    use crate::formats::business::validate::validate_issued;
    use crate::formats::business::yaml::parse_yaml;

    fn load(path: &str) -> Issued {
        let files = fixture_repo();
        let text = &files[&format!(".kh/business/{path}")];
        validate_issued(&parse_yaml(text).unwrap()).unwrap()
    }

    fn credit_for(i: &Issued, gross: i64) -> Issued {
        let mut c = i.clone();
        c.number = "RE-2026-0002".into();
        c.kind = "credit-note".into();
        c.type_code = Some(381);
        c.corrects = Some(i.number.clone());
        c.totals.gross = gross;
        c
    }

    fn pay(amount: i64, invoice: &str) -> Payment {
        Payment {
            id: "01M5KA3Q00W16BGNTZ49EKRX28".into(),
            date: "2026-11-02".into(),
            invoice: invoice.into(),
            amount,
            method: None,
            ref_: None,
        }
    }

    fn event(doc: &str, ty: &str, at: &str) -> DocEvent {
        DocEvent {
            id: "01M5KA3Q00W16BGNTZ49EKRX29".into(),
            at: at.into(),
            doc: doc.into(),
            type_: ty.into(),
            note: None,
        }
    }

    fn ev(doc: &str, ty: &str) -> DocEvent {
        event(doc, ty, "2026-10-27T10:00:00Z")
    }

    const INV: &str = "RE-2026-0001";

    fn inv() -> Issued {
        // The Rust fixture has gross 84788 where the TS one has 100138: pin the TS figure.
        let mut i = load("invoices/2026/RE-2026-0001.yaml");
        i.totals.gross = 100138;
        i
    }

    fn st(i: &Issued, p: &[Payment], c: &[Issued], e: &[DocEvent], today: &str) -> InvoiceStatus {
        derive_invoice_status(i, p, c, e, today)
    }

    #[test]
    fn zero_gross_is_paid_not_credited() {
        let mut zero = inv();
        zero.totals = Totals {
            net: 0,
            vat: 0,
            gross: 0,
            breakdown: vec![],
        };
        assert_eq!(
            st(&zero, &[], &[], &[], "2026-10-27").state,
            InvoiceState::Paid
        );
    }

    #[test]
    fn issued_then_sent() {
        let i = inv();
        let s = st(&i, &[], &[], &[], "2026-11-01");
        assert_eq!(
            (s.state, s.open, s.paid, s.credited, s.overpaid),
            (InvoiceState::Issued, 100138, 0, 0, 0)
        );
        for t in ["sent", "downloaded"] {
            assert_eq!(
                st(&i, &[], &[], &[ev(INV, t)], "2026-11-01").state,
                InvoiceState::Sent
            );
        }
        assert_eq!(
            st(&i, &[], &[], &[ev("RE-2026-0009", "sent")], "2026-11-01").state,
            InvoiceState::Issued
        );
    }

    #[test]
    fn part_paid_and_overdue() {
        let i = inv();
        let p = [pay(50000, INV)];
        let s = st(&i, &p, &[], &[], "2026-11-01");
        assert_eq!((s.state, s.open), (InvoiceState::PartPaid, 50138));
        assert_eq!(
            st(&i, &p, &[], &[], "2026-11-09").state,
            InvoiceState::PartPaid
        );
        assert_eq!(
            st(&i, &p, &[], &[], "2026-11-10").state,
            InvoiceState::Overdue
        );
        assert_eq!(
            st(&i, &[], &[], &[], "2026-11-10").state,
            InvoiceState::Overdue
        );
    }

    #[test]
    fn paid_and_overpaid() {
        let i = inv();
        let s = st(&i, &[pay(110000, INV)], &[], &[], "2026-11-10");
        assert_eq!(
            (s.state, s.open, s.paid, s.overpaid),
            (InvoiceState::Paid, 0, 110000, 9862)
        );
        let s = st(
            &i,
            &[pay(50000, INV), pay(50138, INV)],
            &[],
            &[],
            "2026-11-10",
        );
        assert_eq!((s.state, s.open, s.overpaid), (InvoiceState::Paid, 0, 0));
    }

    #[test]
    fn credited() {
        let i = inv();
        let c = [credit_for(&i, i.totals.gross)];
        let s = st(&i, &[], &c, &[], "2026-12-01");
        assert_eq!(
            (s.state, s.credited, s.open),
            (InvoiceState::Credited, 100138, 0)
        );
        let s = st(&i, &[pay(100138, INV)], &c, &[], "2026-12-01");
        assert_eq!((s.state, s.overpaid), (InvoiceState::Credited, 100138));
        let s = st(&i, &[], &[credit_for(&i, 38)], &[], "2026-11-01");
        assert_eq!(
            (s.state, s.credited, s.open),
            (InvoiceState::Issued, 38, 100100)
        );
    }

    #[test]
    fn ignores_other_invoices() {
        let i = inv();
        let mut other = credit_for(&i, i.totals.gross);
        other.corrects = Some("RE-2026-0009".into());
        let s = st(
            &i,
            &[pay(100138, "RE-2026-0009")],
            &[other],
            &[],
            "2026-11-01",
        );
        assert_eq!((s.state, s.paid, s.credited), (InvoiceState::Issued, 0, 0));
    }

    fn offer() -> Issued {
        // The Rust fixture's valid_until is 2026-09-30; the TS one 2026-10-15.
        let mut o = load("offers/2026/AN-2026-001.yaml");
        o.valid_until = Some("2026-10-15".into());
        o
    }

    #[test]
    fn superseded_first() {
        let o = offer();
        let mut o2 = o.clone();
        o2.number = "AN-2026-002".into();
        o2.supersedes = Some(o.number.clone());
        assert_eq!(
            derive_offer_status(&o, &[ev(&o.number, "accepted")], &[o2], "2026-10-01"),
            OfferStatus::Superseded
        );
    }

    #[test]
    fn latest_decision_wins() {
        let o = offer();
        let n = &o.number;
        let events = vec![
            event(n, "declined", "2026-09-20T09:00:00Z"),
            event(n, "accepted", "2026-09-21T09:00:00Z"),
        ];
        let rev: Vec<_> = events.iter().rev().cloned().collect();
        assert_eq!(
            derive_offer_status(&o, &events, &[], "2027-01-01"),
            OfferStatus::Accepted
        );
        assert_eq!(
            derive_offer_status(&o, &rev, &[], "2027-01-01"),
            OfferStatus::Accepted
        );
        assert_eq!(
            derive_offer_status(&o, &[ev(n, "declined")], &[], "2026-09-20"),
            OfferStatus::Declined
        );
    }

    #[test]
    fn event_times_are_instants() {
        let o = offer();
        let n = &o.number;
        let events = vec![
            event(n, "accepted", "2026-10-20T10:00:00+02:00"),
            event(n, "declined", "2026-10-20T09:30:00Z"),
        ];
        let rev: Vec<_> = events.iter().rev().cloned().collect();
        assert_eq!(
            derive_offer_status(&o, &events, &[], "2027-01-01"),
            OfferStatus::Declined
        );
        assert_eq!(
            derive_offer_status(&o, &rev, &[], "2027-01-01"),
            OfferStatus::Declined
        );
    }

    #[test]
    fn expiry_sent_issued() {
        let o = offer();
        assert_eq!(
            derive_offer_status(&o, &[], &[], "2027-01-01"),
            OfferStatus::Expired
        );
        assert_eq!(
            derive_offer_status(&o, &[], &[], "2026-10-15"),
            OfferStatus::Issued
        );
        assert_eq!(
            derive_offer_status(&o, &[ev(&o.number, "sent")], &[], "2026-10-01"),
            OfferStatus::Sent
        );
        assert_eq!(
            derive_offer_status(&o, &[], &[], "2026-10-01"),
            OfferStatus::Issued
        );
    }
}
