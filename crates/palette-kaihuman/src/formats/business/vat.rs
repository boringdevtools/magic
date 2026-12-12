//! VAT summary per period (REF formats/business/vat.ts): `period_range`, `vat_summary`
//! (accrual and cash basis).
//!
//! Owner: kh D2. Deviations: `period_range` returns `Err("Invalid period: <p>")` instead of
//! throwing; string ordering is by bytes (TS `localeCompare` on ISO dates, ULIDs and numbers
//! agrees for these ASCII alphanumerics).

use std::collections::HashMap;

use super::records::{Issued, VAT_CATEGORIES};
use super::repo::BusinessRepo;

/// `YYYY-MM`, `YYYY-Qn` or `YYYY`.
pub type VatPeriod = str;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VatOutputRow {
    pub rate: String,
    pub category: String,
    pub taxable: i64,
    pub tax: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VatBasis {
    Accrual,
    Cash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VatSummary {
    /// Small-business regime (`reason: 'small-business'`).
    NotApplicable { period: String },
    Applicable {
        period: String,
        basis: VatBasis,
        output: Vec<VatOutputRow>,
        output_tax: i64,
        input_tax: i64,
        reverse_charge_net: i64,
        payable: i64,
    },
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Inclusive ISO date bounds `(start, end)` of a period.
pub fn period_range(period: &str) -> Result<(String, String), String> {
    let bad = || format!("Invalid period: {period}");
    let b = period.as_bytes();
    if b.len() < 4 || !b[..4].iter().all(u8::is_ascii_digit) {
        return Err(bad());
    }
    let year: i32 = period[..4].parse().map_err(|_| bad())?;
    let rest = &period[4..];
    let (first, last) = if rest.is_empty() {
        (1, 12)
    } else if let Some(q) = rest.strip_prefix("-Q") {
        match q {
            "1" | "2" | "3" | "4" => {
                let q: u32 = q.parse().map_err(|_| bad())?;
                (q * 3 - 2, q * 3)
            }
            _ => return Err(bad()),
        }
    } else if let Some(m) = rest.strip_prefix('-') {
        let ok = m.len() == 2 && m.bytes().all(|c| c.is_ascii_digit());
        let m: u32 = m.parse().map_err(|_| bad())?;
        if !ok || !(1..=12).contains(&m) {
            return Err(bad());
        }
        (m, m)
    } else {
        return Err(bad());
    };
    Ok((
        format!("{year:04}-{first:02}-01"),
        format!("{year:04}-{last:02}-{:02}", days_in_month(year, last)),
    ))
}

/// `amount * part / whole`, rounded half up away from zero, in exact integer arithmetic.
fn share(amount: i64, part: i64, whole: i64) -> i64 {
    let n = i128::from(amount) * i128::from(part);
    let d = i128::from(whole);
    let r = (2 * n.abs() + d) / (2 * d);
    (if n < 0 { -r } else { r }) as i64
}

/// The part of `amount` that belongs to the first `paid` of `gross`. Reaching the gross gives
/// the whole amount.
fn allocated(amount: i64, paid: i64, gross: i64) -> i64 {
    if paid >= gross || gross <= 0 {
        amount
    } else {
        share(amount, paid, gross)
    }
}

/// Insertion-ordered rows by `category|rate`.
#[derive(Default)]
struct Rows(Vec<(String, VatOutputRow)>);

impl Rows {
    fn entry(&mut self, category: &str, rate: &str) -> &mut VatOutputRow {
        let key = format!("{category}|{rate}");
        let i = match self.0.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.0.push((
                    key,
                    VatOutputRow {
                        rate: rate.to_string(),
                        category: category.to_string(),
                        taxable: 0,
                        tax: 0,
                    },
                ));
                self.0.len() - 1
            }
        };
        &mut self.0[i].1
    }

    fn add(&mut self, category: &str, rate: &str, taxable: i64, tax: i64) {
        let row = self.entry(category, rate);
        row.taxable += taxable;
        row.tax += tax;
    }
}

struct State {
    gross: i64,
    paid: i64,
    rows: Rows,
    taxed: HashMap<String, (i64, i64)>,
}

impl State {
    fn add_doc(&mut self, doc: &Issued, sign: i64) {
        self.gross += sign * doc.totals.gross;
        for b in &doc.totals.breakdown {
            self.rows
                .add(&b.category, &b.rate, sign * b.taxable, sign * b.tax);
        }
    }
}

enum EventKind<'a> {
    Payment(i64),
    Credit(&'a Issued),
}

struct Event<'a> {
    date: &'a str,
    order: &'a str,
    invoice: &'a str,
    kind: EventKind<'a>,
}

fn number(s: &str) -> f64 {
    s.trim().parse().unwrap_or(f64::NAN)
}

pub fn vat_summary(repo: &BusinessRepo, period: &str) -> Result<VatSummary, String> {
    let (start, end) = period_range(period)?;
    if repo
        .profile
        .as_ref()
        .is_some_and(|p| p.vat_regime == "small-business")
    {
        return Ok(VatSummary::NotApplicable {
            period: period.to_string(),
        });
    }
    let basis = match repo.profile.as_ref().and_then(|p| p.vat_basis.as_deref()) {
        Some("cash") => VatBasis::Cash,
        _ => VatBasis::Accrual,
    };
    let in_period = |d: &str| d >= start.as_str() && d <= end.as_str();

    let mut rows = Rows::default();
    let add_doc = |rows: &mut Rows, doc: &Issued, sign: i64| {
        for b in &doc.totals.breakdown {
            rows.add(&b.category, &b.rate, sign * b.taxable, sign * b.tax);
        }
    };

    let mut invoices: HashMap<&str, &Issued> = HashMap::new();
    let mut credit_notes: Vec<&Issued> = Vec::new();
    for l in &repo.issued {
        match l.doc.kind.as_str() {
            "invoice" => {
                invoices.insert(&l.doc.number, &l.doc);
            }
            "credit-note" => credit_notes.push(&l.doc),
            _ => {}
        }
    }
    // Ist nets a credit note into the invoice it corrects; one without a known invoice, and
    // every credit note under Soll, counts by its issue date.
    let netted = |c: &Issued| {
        basis == VatBasis::Cash
            && c.corrects
                .as_deref()
                .is_some_and(|k| invoices.contains_key(k))
    };
    for c in &credit_notes {
        if !netted(c) && in_period(&c.issue_date) {
            add_doc(&mut rows, c, -1);
        }
    }

    if basis == VatBasis::Accrual {
        for doc in invoices.values() {
            if in_period(&doc.issue_date) {
                add_doc(&mut rows, doc, 1);
            }
        }
    } else {
        let mut events: Vec<Event> = repo
            .payments
            .iter()
            .filter(|p| invoices.contains_key(p.invoice.as_str()))
            .map(|p| Event {
                date: &p.date,
                order: &p.id,
                invoice: &p.invoice,
                kind: EventKind::Payment(p.amount),
            })
            .collect();
        events.extend(credit_notes.iter().filter(|c| netted(c)).map(|c| Event {
            date: &c.issue_date,
            order: &c.number,
            invoice: c.corrects.as_deref().unwrap_or(""),
            kind: EventKind::Credit(c),
        }));
        events.sort_by(|a, b| a.date.cmp(b.date).then(a.order.cmp(b.order)));

        let mut states: HashMap<&str, State> = HashMap::new();
        for e in &events {
            if e.date > end.as_str() {
                break;
            }
            let state = states.entry(e.invoice).or_insert_with(|| {
                let mut s = State {
                    gross: 0,
                    paid: 0,
                    rows: Rows::default(),
                    taxed: HashMap::new(),
                };
                if let Some(inv) = invoices.get(e.invoice) {
                    s.add_doc(inv, 1);
                }
                s
            });
            match e.kind {
                EventKind::Payment(a) => state.paid += a,
                EventKind::Credit(doc) => state.add_doc(doc, -1),
            }
            // What payments so far cover of the effective invoice.
            let paid = state.paid.min(state.gross);
            let gross = state.gross;
            for (key, row) in &state.rows.0 {
                let done = state.taxed.get(key).copied().unwrap_or((0, 0));
                let target = (
                    allocated(row.taxable, paid, gross),
                    allocated(row.tax, paid, gross),
                );
                let (taxable, tax) = (target.0 - done.0, target.1 - done.1);
                state.taxed.insert(key.clone(), target);
                if in_period(e.date) && (taxable != 0 || tax != 0) {
                    rows.add(&row.category, &row.rate, taxable, tax);
                }
            }
        }
    }

    let cat_index = |c: &str| VAT_CATEGORIES.iter().position(|x| *x == c);
    let mut output: Vec<VatOutputRow> = rows.0.into_iter().map(|(_, r)| r).collect();
    output.sort_by(|a, b| {
        cat_index(&a.category).cmp(&cat_index(&b.category)).then(
            number(&b.rate)
                .partial_cmp(&number(&a.rate))
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    let output_tax = output.iter().map(|r| r.tax).sum();
    let input_tax = repo
        .expenses
        .iter()
        .filter(|e| in_period(&e.date))
        .map(|e| e.vat)
        .sum::<i64>();
    let reverse_charge_net = output
        .iter()
        .filter(|r| r.category == "AE")
        .map(|r| r.taxable)
        .sum();
    Ok(VatSummary::Applicable {
        period: period.to_string(),
        basis,
        output,
        output_tax,
        input_tax,
        reverse_charge_net,
        payable: output_tax - input_tax,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use crate::formats::business::records::{
        BreakdownRow, BusinessProfile, Expense, Payment, Totals,
    };
    use crate::formats::business::repo::{LoadedIssued, fixture::fixture_repo, load_business_repo};

    use super::*;

    fn loaded() -> BusinessRepo {
        load_business_repo(&fixture_repo(), &[])
    }

    fn profile() -> BusinessProfile {
        loaded().profile.unwrap()
    }

    fn row(category: &str, rate: &str, taxable: i64, tax: i64) -> BreakdownRow {
        BreakdownRow {
            category: category.into(),
            rate: rate.into(),
            taxable,
            tax,
            exemption_reason: None,
        }
    }

    fn s19(taxable: i64, tax: i64) -> Totals {
        Totals {
            net: taxable,
            vat: tax,
            gross: taxable + tax,
            breakdown: vec![row("S", "19", taxable, tax)],
        }
    }

    /// The TS fixture invoice: 2026-10-26, S 19 83250/15818 + S 7 1000/70, gross 100138.
    fn base() -> Issued {
        let mut doc = loaded()
            .issued
            .into_iter()
            .find(|l| l.doc.number == "RE-2026-0001")
            .unwrap()
            .doc;
        doc.totals = Totals {
            net: 84250,
            vat: 15888,
            gross: 100138,
            breakdown: vec![row("S", "19", 83250, 15818), row("S", "7", 1000, 70)],
        };
        doc
    }

    fn invoice(number: &str, issue_date: &str, totals: Totals) -> Issued {
        Issued {
            number: number.into(),
            issue_date: issue_date.into(),
            totals,
            ..base()
        }
    }

    fn credit(number: &str, issue_date: &str, totals: Totals) -> Issued {
        Issued {
            kind: "credit-note".into(),
            type_code: Some(381),
            corrects: Some("RE-2026-0001".into()),
            ..invoice(number, issue_date, totals)
        }
    }

    thread_local!(static SEQ: Cell<u32> = const { Cell::new(0) });

    fn pay(date: &str, invoice: &str, amount: i64) -> Payment {
        let n = SEQ.with(|s| {
            s.set(s.get() + 1);
            s.get()
        });
        Payment {
            id: format!("01M5KA3Q00W16BGNTZ49EKR{n:03}"),
            date: date.into(),
            invoice: invoice.into(),
            amount,
            method: None,
            ref_: None,
        }
    }

    fn expense(date: &str, vat: i64) -> Expense {
        Expense {
            id: "01M55FJ500NTZ49EKRX27CHPV0".into(),
            date: date.into(),
            supplier: "Shop".into(),
            description: "Laptop".into(),
            category: "hardware".into(),
            net: 10000,
            vat,
            gross: 10000 + vat,
            vat_rate: "19".into(),
            client: None,
            project: None,
            receipt: None,
        }
    }

    fn repo_of(
        issued: Vec<Issued>,
        payments: Vec<Payment>,
        expenses: Vec<Expense>,
        profile: Option<BusinessProfile>,
    ) -> BusinessRepo {
        BusinessRepo {
            profile,
            issued: issued
                .into_iter()
                .map(|doc| LoadedIssued {
                    path: format!(".kh/business/invoices/2026/{}.yaml", doc.number),
                    doc,
                })
                .collect(),
            payments,
            expenses,
            ..BusinessRepo::default()
        }
    }

    fn cash() -> BusinessProfile {
        BusinessProfile {
            vat_basis: Some("cash".into()),
            ..profile()
        }
    }

    fn sum(repo: &BusinessRepo, p: &str) -> (Vec<VatOutputRow>, i64, i64, i64, i64) {
        match vat_summary(repo, p).unwrap() {
            VatSummary::Applicable {
                output,
                output_tax,
                input_tax,
                reverse_charge_net,
                payable,
                ..
            } => (output, output_tax, input_tax, reverse_charge_net, payable),
            VatSummary::NotApplicable { .. } => panic!("not applicable"),
        }
    }

    fn out(rate: &str, category: &str, taxable: i64, tax: i64) -> VatOutputRow {
        VatOutputRow {
            rate: rate.into(),
            category: category.into(),
            taxable,
            tax,
        }
    }

    #[test]
    fn period_range_covers_quarters_months_and_years() {
        let r = |p| period_range(p).unwrap();
        assert_eq!(r("2026-Q4"), ("2026-10-01".into(), "2026-12-31".into()));
        assert_eq!(r("2026-Q1"), ("2026-01-01".into(), "2026-03-31".into()));
        assert_eq!(r("2026-02"), ("2026-02-01".into(), "2026-02-28".into()));
        assert_eq!(r("2028-02").1, "2028-02-29");
        assert_eq!(r("2026"), ("2026-01-01".into(), "2026-12-31".into()));
    }

    #[test]
    fn period_range_errors_on_a_bad_period() {
        for p in ["2026-Q5", "2026-13", "2026-00", "26", "2026-1", "x"] {
            assert_eq!(period_range(p), Err(format!("Invalid period: {p}")), "{p}");
        }
    }

    #[test]
    fn accrual_counts_by_issue_date_grouped_by_category_and_rate() {
        let mut offer = invoice("AN-2026-001", "2026-11-01", s19(1000, 190));
        offer.kind = "offer".into();
        offer.type_code = None;
        let repo = repo_of(
            vec![
                base(),
                invoice("RE-2026-0002", "2026-12-31", s19(10000, 1900)),
                credit("RE-2026-0003", "2026-11-15", s19(2000, 380)),
                invoice("RE-2026-0004", "2026-09-30", s19(50000, 9500)),
                offer,
            ],
            vec![],
            vec![expense("2026-11-03", 1900), expense("2027-01-01", 500)],
            Some(profile()),
        );
        assert_eq!(
            vat_summary(&repo, "2026-Q4").unwrap(),
            VatSummary::Applicable {
                period: "2026-Q4".into(),
                basis: VatBasis::Accrual,
                output: vec![out("19", "S", 91250, 17338), out("7", "S", 1000, 70)],
                output_tax: 17408,
                input_tax: 1900,
                reverse_charge_net: 0,
                payable: 15508,
            }
        );
    }

    #[test]
    fn reports_reverse_charge_net_from_ae_rows() {
        let ae = Totals {
            net: 30000,
            vat: 0,
            gross: 30000,
            breakdown: vec![BreakdownRow {
                exemption_reason: Some("Reverse charge".into()),
                ..row("AE", "0", 30000, 0)
            }],
        };
        let repo = repo_of(
            vec![invoice("RE-2026-0002", "2026-11-01", ae)],
            vec![],
            vec![],
            Some(profile()),
        );
        let (_, tax, _, rc, payable) = sum(&repo, "2026-11");
        assert_eq!((rc, tax, payable), (30000, 0, 0));
    }

    #[test]
    fn is_accrual_when_the_profile_is_missing() {
        let repo = repo_of(vec![], vec![], vec![], None);
        assert!(matches!(
            vat_summary(&repo, "2026").unwrap(),
            VatSummary::Applicable {
                basis: VatBasis::Accrual,
                ..
            }
        ));
    }

    #[test]
    fn cash_splits_vat_across_part_payments_and_sums_exactly() {
        let inv = invoice("RE-2026-0002", "2026-01-10", s19(10000, 1900));
        let repo = repo_of(
            vec![inv.clone()],
            vec![
                pay("2026-02-01", &inv.number, 5000),
                pay("2026-04-15", &inv.number, 6900),
            ],
            vec![],
            Some(cash()),
        );
        let q1 = sum(&repo, "2026-Q1");
        assert_eq!(q1.0, vec![out("19", "S", 4202, 798)]);
        assert_eq!(q1.1, 798);
        let q2 = sum(&repo, "2026-Q2");
        assert_eq!(q2.0, vec![out("19", "S", 5798, 1102)]);
        assert_eq!(q2.1, 1102);
        assert_eq!(sum(&repo, "2026").1, 1900);
        assert!(matches!(
            vat_summary(&repo, "2026").unwrap(),
            VatSummary::Applicable {
                basis: VatBasis::Cash,
                ..
            }
        ));
    }

    #[test]
    fn splits_several_rows_and_gives_the_completing_payment_the_exact_remainder() {
        let inv = Issued {
            issue_date: "2026-01-10".into(),
            ..base()
        };
        let repo = repo_of(
            vec![inv.clone()],
            vec![
                pay("2026-01-15", &inv.number, 33379),
                pay("2026-05-15", &inv.number, 33379),
                pay("2026-08-15", &inv.number, 33380),
            ],
            vec![],
            Some(cash()),
        );
        let rows: Vec<VatOutputRow> = ["2026-Q1", "2026-Q2", "2026-Q3"]
            .iter()
            .flat_map(|p| sum(&repo, p).0)
            .collect();
        let total = |rate: &str, tax: bool| -> i64 {
            rows.iter()
                .filter(|r| r.rate == rate)
                .map(|r| if tax { r.tax } else { r.taxable })
                .sum()
        };
        assert_eq!(total("19", true), 15818);
        assert_eq!(total("7", true), 70);
        assert_eq!(total("19", false), 83250);
        assert_eq!(total("7", false), 1000);
    }

    #[test]
    fn cash_caps_at_invoice_gross() {
        let inv = invoice("RE-2026-0002", "2026-01-10", s19(10000, 1900));
        let cn = Issued {
            corrects: Some(inv.number.clone()),
            ..credit("RE-2026-0003", "2026-05-02", s19(1000, 190))
        };
        let repo = repo_of(
            vec![inv.clone(), cn.clone()],
            vec![
                pay("2026-02-01", &inv.number, 11000),
                pay("2026-04-15", &inv.number, 5000),
                pay("2026-06-01", &inv.number, 100),
                pay("2026-06-02", &cn.number, 1190),
            ],
            vec![],
            Some(cash()),
        );
        assert_eq!(sum(&repo, "2026-Q1").1, 1756);
        assert_eq!(sum(&repo, "2026-Q2").1, 144 - 190);
        assert_eq!(sum(&repo, "2026").1, 1900 - 190);
    }

    #[test]
    fn cash_nets_a_cancelling_credit_note_into_an_unpaid_invoice() {
        let inv = invoice("RE-2026-0001", "2026-01-10", s19(1000, 190));
        let cn = credit("RE-2026-0002", "2026-01-20", s19(1000, 190));
        let re = invoice("RE-2026-0003", "2026-01-21", s19(1000, 190));
        let repo = repo_of(
            vec![inv, cn, re.clone()],
            vec![pay("2026-02-01", &re.number, 1190)],
            vec![],
            Some(cash()),
        );
        let q1 = sum(&repo, "2026-Q1");
        assert_eq!(q1.0, vec![out("19", "S", 1000, 190)]);
        assert_eq!(q1.1, 190);
    }

    #[test]
    fn cash_shares_payments_against_the_gross_left_after_a_credit_note() {
        let inv = invoice("RE-2026-0001", "2026-01-10", s19(1000, 190));
        let cn = credit("RE-2026-0002", "2026-01-20", s19(500, 95));
        let repo = repo_of(
            vec![inv.clone(), cn],
            vec![pay("2026-02-01", &inv.number, 595)],
            vec![],
            Some(cash()),
        );
        let q1 = sum(&repo, "2026-Q1");
        assert_eq!(q1.0, vec![out("19", "S", 500, 95)]);
        assert_eq!(q1.1, 95);
    }

    #[test]
    fn cash_counts_a_credit_note_only_for_vat_already_taxed_beyond_the_new_gross() {
        let inv = invoice("RE-2026-0001", "2026-01-10", s19(1000, 190));
        let cn = credit("RE-2026-0002", "2026-04-20", s19(500, 95));
        let repo = repo_of(
            vec![inv.clone(), cn],
            vec![pay("2026-02-01", &inv.number, 714)],
            vec![],
            Some(cash()),
        );
        assert_eq!(sum(&repo, "2026-Q1").1, 114);
        assert_eq!(sum(&repo, "2026-Q2").1, -19);
    }

    #[test]
    fn ignores_payments_outside_the_period_but_counts_them_as_paid_before() {
        let inv = invoice("RE-2026-0002", "2025-12-10", s19(10000, 1900));
        let repo = repo_of(
            vec![inv.clone()],
            vec![
                pay("2025-12-20", &inv.number, 5000),
                pay("2026-01-05", &inv.number, 6900),
            ],
            vec![expense("2026-02-01", 300)],
            Some(cash()),
        );
        let q1 = sum(&repo, "2026-Q1");
        assert_eq!((q1.1, q1.2, q1.4), (1102, 300, 802));
    }

    #[test]
    fn small_business_is_not_applicable() {
        let p = BusinessProfile {
            vat_regime: "small-business".into(),
            ..profile()
        };
        let repo = repo_of(vec![base()], vec![], vec![], Some(p));
        assert_eq!(
            vat_summary(&repo, "2026-Q4").unwrap(),
            VatSummary::NotApplicable {
                period: "2026-Q4".into()
            }
        );
    }
}
