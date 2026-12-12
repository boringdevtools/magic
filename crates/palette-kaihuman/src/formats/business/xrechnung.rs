//! XRechnung 3.0 (UBL 2.1 and UN/CEFACT CII D16B) from plain EN 16931 data (REF
//! formats/business/xrechnung.ts). The serialisers only format the strings `to_en16931`
//! produced and never invent data: what XRechnung demands beyond EN 16931 and the record lacks
//! is reported by `xrechnung_gaps`. Element order follows the XSDs. Owner: E1
//! (docs/plans/kh-cli-plan.md section 7).

use std::sync::LazyLock;

use regex::Regex;

use super::en16931::{En16931Invoice, En16931Line, En16931Party};
use super::xml::{XmlNode, el, render_xml, sel, txt};

const XRECHNUNG_ID: &str = "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
const EN16931_ID: &str = "urn:cen.eu:en16931:2017";
const PROFILE_ID: &str = "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0";

// --- electronic address (BT-34 / BT-49) ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElectronicAddress {
    pub scheme: String,
    pub id: String,
}

static EXPLICIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{4}|EM):(.+)$").unwrap());
static LEITWEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{2,12}(-[A-Za-z0-9]{1,30})?-[0-9]{2}$").unwrap());

fn addr(scheme: &str, id: &str) -> ElectronicAddress {
    ElectronicAddress {
        scheme: scheme.to_string(),
        id: id.to_string(),
    }
}

/// `SCHEME:value` as written, an e-mail as `EM`, a Leitweg-ID as `0204`; else unknown.
pub fn electronic_address(raw: &str) -> Option<ElectronicAddress> {
    let text = raw.trim();
    if let Some(c) = EXPLICIT.captures(text) {
        return Some(addr(&c[1], c[2].trim()));
    }
    if text.contains('@') {
        return Some(addr("EM", text));
    }
    if LEITWEG.is_match(text) {
        return Some(addr("0204", text));
    }
    None
}

fn or_none(raw: Option<&str>) -> Option<ElectronicAddress> {
    raw.filter(|r| !r.is_empty()).and_then(electronic_address)
}

fn seller_address(e: &En16931Invoice) -> Option<ElectronicAddress> {
    or_none(e.seller.electronic_address.as_deref())
        .or_else(|| or_none(e.seller.contact.as_ref().and_then(|c| c.email.as_deref())))
}

fn buyer_address(e: &En16931Invoice) -> Option<ElectronicAddress> {
    let leitweg = e
        .buyer_reference
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && LEITWEG.is_match(r))
        .map(|r| addr("0204", r));
    or_none(e.buyer.electronic_address.as_deref())
        .or(leitweg)
        .or_else(|| or_none(e.buyer.contact.as_ref().and_then(|c| c.email.as_deref())))
}

// --- gaps ----------------------------------------------------------------------------------

fn blank(s: Option<&str>) -> bool {
    s.is_none_or(str::is_empty)
}

/// What XRechnung requires beyond EN 16931 and the record lacks; empty means complete.
pub fn xrechnung_gaps(e: &En16931Invoice) -> Vec<String> {
    let mut gaps: Vec<&str> = Vec::new();
    if blank(e.buyer_reference.as_deref()) {
        gaps.push(
            "Buyer reference (BT-10, BR-DE-15): set buyer_reference or the client Leitweg-ID.",
        );
    }
    if blank(e.seller.vat_id.as_deref()) && blank(e.seller.tax_number.as_deref()) {
        gaps.push("Seller VAT id or tax number (BT-31 / BT-32, BR-CO-26, BR-DE-16).");
    }
    let c = e.seller.contact.as_ref();
    if blank(c.map(|c| c.name.as_str())) {
        gaps.push("Seller contact name (BT-41, BR-DE-5).");
    }
    if blank(c.and_then(|c| c.phone.as_deref())) {
        gaps.push("Seller contact phone (BT-42, BR-DE-6).");
    }
    if blank(c.and_then(|c| c.email.as_deref())) {
        gaps.push("Seller contact e-mail (BT-43, BR-DE-7).");
    }
    if seller_address(e).is_none() {
        gaps.push("Seller electronic address (BT-34): set electronic_address or a contact e-mail.");
    }
    if buyer_address(e).is_none() {
        gaps.push(
            "Buyer electronic address (BT-49): set electronic_address, a Leitweg-ID or a contact e-mail.",
        );
    }
    for b in &e.vat_breakdown {
        if b.category_code == "E" && blank(b.exemption_reason.as_deref()) {
            gaps.push("VAT category E needs an exemption reason (BT-120, BR-E-10).");
        }
    }
    gaps.into_iter().map(String::from).collect()
}

// --- shared helpers ------------------------------------------------------------------------

const NO_VAT: [&str; 5] = ["E", "AE", "K", "O", "Z"];

/// `"19.00"` -> `"19"`, so a line and its breakdown row spell the same rate the same way.
fn canonical(rate: &str) -> String {
    if rate.contains('.') {
        let r = rate.trim_end_matches('0');
        r.strip_suffix('.').unwrap_or(r).to_string()
    } else {
        rate.to_string()
    }
}

/// The rate to write, or `None` where none is allowed (category O).
fn rate_text(category: &str, rate: &str) -> Option<String> {
    if category == "O" {
        None
    } else if NO_VAT.contains(&category) {
        Some("0".to_string())
    } else {
        Some(canonical(rate))
    }
}

/// BR-AE-10, BR-IC-10 and BR-O-10 need a reason code or text; these categories have a fixed code.
fn exemption_code(category: &str) -> Option<&'static str> {
    match category {
        "AE" => Some("VATEX-EU-AE"),
        "K" => Some("VATEX-EU-IC"),
        "O" => Some("VATEX-EU-O"),
        _ => None,
    }
}

/// `/^0+(\.0+)?$/`
fn is_zero(amount: &str) -> bool {
    let (int, frac) = match amount.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (amount, None),
    };
    let zeros = |s: &str| !s.is_empty() && s.bytes().all(|b| b == b'0');
    zeros(int) && frac.is_none_or(zeros)
}

/// BT-81 for a document without payment instructions: `1` = instrument not defined (BR-DE-1).
fn payment_code(e: &En16931Invoice) -> &str {
    e.payment_means.as_ref().map_or("1", |p| p.code.as_str())
}

/// BT-20, needed when money is due but no due date says when (BR-CO-25).
fn payment_terms_note(e: &En16931Invoice) -> Option<&'static str> {
    if !blank(e.due_date.as_deref()) || is_zero(&e.totals.payable) {
        return None;
    }
    Some(if e.type_code == "381" {
        "Credit note: the seller refunds the amount or offsets it against open invoices."
    } else {
        "Payable on receipt."
    })
}

fn compact_date(d: &str) -> String {
    d.replace('-', "")
}

fn t(name: &str, text: Option<&str>) -> Option<XmlNode> {
    txt(name, text, &[])
}

fn ts(name: &str, text: &str) -> Option<XmlNode> {
    txt(name, Some(text), &[])
}

/// TS `cond && el(..)`: `Some` only when `cond`.
fn when(cond: bool, node: impl FnOnce() -> Option<XmlNode>) -> Option<XmlNode> {
    if cond { node() } else { None }
}

// --- UBL -----------------------------------------------------------------------------------

const NS_UBL_INVOICE: &str = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
const NS_UBL_CREDIT: &str = "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";
const NS_UBL_CAC: &str = "urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2";
const NS_UBL_CBC: &str = "urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2";

fn tax_scheme(id: &str) -> Option<XmlNode> {
    sel("cac:TaxScheme", vec![ts("cbc:ID", id)])
}

/// BT-29 for a seller without VAT id: BR-CO-26 accepts only BT-29, BT-30 or BT-31, and a small
/// business often has nothing but its tax number, which does identify it.
fn seller_id(p: &En16931Party, seller: bool) -> Option<&str> {
    if seller && blank(p.vat_id.as_deref()) {
        p.tax_number.as_deref()
    } else {
        None
    }
}

fn present(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|v| !v.is_empty())
}

/// `seller` adds what EN 16931 defines only for the seller: BT-29, BT-32 and the contact (BG-6).
fn ubl_party(
    p: &En16931Party,
    endpoint: Option<ElectronicAddress>,
    seller: bool,
) -> Option<XmlNode> {
    let sid = seller_id(p, seller).filter(|s| !s.is_empty());
    sel(
        "cac:Party",
        vec![
            endpoint
                .and_then(|ep| txt("cbc:EndpointID", Some(&ep.id), &[("schemeID", &ep.scheme)])),
            sid.and_then(|id| sel("cac:PartyIdentification", vec![ts("cbc:ID", id)])),
            sel(
                "cac:PostalAddress",
                vec![
                    ts("cbc:StreetName", &p.address.street),
                    ts("cbc:CityName", &p.address.city),
                    ts("cbc:PostalZone", &p.address.postcode),
                    sel(
                        "cac:Country",
                        vec![ts("cbc:IdentificationCode", &p.address.country)],
                    ),
                ],
            ),
            present(&p.vat_id).and_then(|v| {
                sel(
                    "cac:PartyTaxScheme",
                    vec![ts("cbc:CompanyID", v), tax_scheme("VAT")],
                )
            }),
            present(&p.tax_number).filter(|_| seller).and_then(|n| {
                sel(
                    "cac:PartyTaxScheme",
                    vec![ts("cbc:CompanyID", n), tax_scheme("FC")],
                )
            }),
            sel(
                "cac:PartyLegalEntity",
                vec![ts("cbc:RegistrationName", &p.name)],
            ),
            p.contact.as_ref().filter(|_| seller).and_then(|c| {
                sel(
                    "cac:Contact",
                    vec![
                        ts("cbc:Name", &c.name),
                        t("cbc:Telephone", c.phone.as_deref()),
                        t("cbc:ElectronicMail", c.email.as_deref()),
                    ],
                )
            }),
        ],
    )
}

fn ubl_line(l: &En16931Line, cur: &str, credit: bool) -> Option<XmlNode> {
    let qty = if credit {
        "cbc:CreditedQuantity"
    } else {
        "cbc:InvoicedQuantity"
    };
    sel(
        if credit {
            "cac:CreditNoteLine"
        } else {
            "cac:InvoiceLine"
        },
        vec![
            ts("cbc:ID", &l.id),
            txt(qty, Some(&l.quantity), &[("unitCode", &l.unit_code)]),
            txt(
                "cbc:LineExtensionAmount",
                Some(&l.net_amount),
                &[("currencyID", cur)],
            ),
            sel(
                "cac:Item",
                vec![
                    ts("cbc:Name", &l.name),
                    sel(
                        "cac:ClassifiedTaxCategory",
                        vec![
                            ts("cbc:ID", &l.vat_category),
                            t(
                                "cbc:Percent",
                                rate_text(&l.vat_category, &l.vat_rate).as_deref(),
                            ),
                            tax_scheme("VAT"),
                        ],
                    ),
                ],
            ),
            sel(
                "cac:Price",
                vec![txt(
                    "cbc:PriceAmount",
                    Some(&l.unit_price),
                    &[("currencyID", cur)],
                )],
            ),
        ],
    )
}

pub fn to_ubl(e: &En16931Invoice) -> String {
    let credit = e.type_code == "381";
    let cur: &[(&str, &str)] = &[("currencyID", &e.currency)];
    let note = payment_terms_note(e);
    let pm = e.payment_means.as_ref();
    // A CreditNote has no root DueDate; its BT-9 lives in PaymentMeans.
    let means = sel(
        "cac:PaymentMeans",
        vec![
            ts("cbc:PaymentMeansCode", payment_code(e)),
            when(credit, || t("cbc:PaymentDueDate", e.due_date.as_deref())),
            t("cbc:PaymentID", pm.map(|p| p.reference.as_str())),
            pm.and_then(|pm| {
                sel(
                    "cac:PayeeFinancialAccount",
                    vec![
                        ts("cbc:ID", &pm.iban),
                        present(&pm.bic).and_then(|bic| {
                            sel("cac:FinancialInstitutionBranch", vec![ts("cbc:ID", bic)])
                        }),
                    ],
                )
            }),
        ],
    );
    let mut kids = vec![
        ts("cbc:CustomizationID", XRECHNUNG_ID),
        ts("cbc:ProfileID", PROFILE_ID),
        ts("cbc:ID", &e.invoice_number),
        ts("cbc:IssueDate", &e.issue_date),
        when(!credit, || t("cbc:DueDate", e.due_date.as_deref())),
        ts(
            if credit {
                "cbc:CreditNoteTypeCode"
            } else {
                "cbc:InvoiceTypeCode"
            },
            &e.type_code,
        ),
    ];
    kids.extend(e.notes.iter().map(|n| ts("cbc:Note", n)));
    kids.extend([
        ts("cbc:DocumentCurrencyCode", &e.currency),
        t("cbc:BuyerReference", e.buyer_reference.as_deref()),
        e.service_period.as_ref().and_then(|p| {
            sel(
                "cac:InvoicePeriod",
                vec![ts("cbc:StartDate", &p.start), ts("cbc:EndDate", &p.end)],
            )
        }),
        present(&e.preceding_invoice).and_then(|p| {
            sel(
                "cac:BillingReference",
                vec![sel("cac:InvoiceDocumentReference", vec![ts("cbc:ID", p)])],
            )
        }),
        sel(
            "cac:AccountingSupplierParty",
            vec![ubl_party(&e.seller, seller_address(e), true)],
        ),
        sel(
            "cac:AccountingCustomerParty",
            vec![ubl_party(&e.buyer, buyer_address(e), false)],
        ),
        present(&e.delivery_date)
            .and_then(|d| sel("cac:Delivery", vec![ts("cbc:ActualDeliveryDate", d)])),
        means,
        note.and_then(|n| sel("cac:PaymentTerms", vec![ts("cbc:Note", n)])),
    ]);
    let mut tax = vec![txt("cbc:TaxAmount", Some(&e.totals.tax), cur)];
    tax.extend(e.vat_breakdown.iter().map(|b| {
        sel(
            "cac:TaxSubtotal",
            vec![
                txt("cbc:TaxableAmount", Some(&b.taxable_amount), cur),
                txt("cbc:TaxAmount", Some(&b.tax_amount), cur),
                sel(
                    "cac:TaxCategory",
                    vec![
                        ts("cbc:ID", &b.category_code),
                        t(
                            "cbc:Percent",
                            rate_text(&b.category_code, &b.rate).as_deref(),
                        ),
                        t(
                            "cbc:TaxExemptionReasonCode",
                            exemption_code(&b.category_code),
                        ),
                        t("cbc:TaxExemptionReason", b.exemption_reason.as_deref()),
                        tax_scheme("VAT"),
                    ],
                ),
            ],
        )
    }));
    kids.push(sel("cac:TaxTotal", tax));
    kids.push(sel(
        "cac:LegalMonetaryTotal",
        vec![
            txt(
                "cbc:LineExtensionAmount",
                Some(&e.totals.line_net_total),
                cur,
            ),
            txt("cbc:TaxExclusiveAmount", Some(&e.totals.tax_exclusive), cur),
            txt("cbc:TaxInclusiveAmount", Some(&e.totals.tax_inclusive), cur),
            txt("cbc:PayableAmount", Some(&e.totals.payable), cur),
        ],
    ));
    kids.extend(e.lines.iter().map(|l| ubl_line(l, &e.currency, credit)));
    let root = el(if credit { "CreditNote" } else { "Invoice" }, &[], kids);
    render_xml(
        &root,
        &[
            (
                "",
                if credit {
                    NS_UBL_CREDIT
                } else {
                    NS_UBL_INVOICE
                },
            ),
            ("cac", NS_UBL_CAC),
            ("cbc", NS_UBL_CBC),
        ],
    )
}

// --- CII -----------------------------------------------------------------------------------

const NS_CII: [(&str, &str); 4] = [
    (
        "rsm",
        "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100",
    ),
    (
        "ram",
        "urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100",
    ),
    (
        "udt",
        "urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100",
    ),
    (
        "qdt",
        "urn:un:unece:uncefact:data:standard:QualifiedDataType:100",
    ),
];

fn cii_date(name: &str, date: &str) -> Option<XmlNode> {
    sel(
        name,
        vec![txt(
            "udt:DateTimeString",
            Some(&compact_date(date)),
            &[("format", "102")],
        )],
    )
}

fn cii_party(
    name: &str,
    p: &En16931Party,
    endpoint: Option<ElectronicAddress>,
    seller: bool,
) -> Option<XmlNode> {
    sel(
        name,
        vec![
            t("ram:ID", seller_id(p, seller)),
            ts("ram:Name", &p.name),
            p.contact.as_ref().filter(|_| seller).and_then(|c| {
                sel(
                    "ram:DefinedTradeContact",
                    vec![
                        ts("ram:PersonName", &c.name),
                        present(&c.phone).and_then(|ph| {
                            sel(
                                "ram:TelephoneUniversalCommunication",
                                vec![ts("ram:CompleteNumber", ph)],
                            )
                        }),
                        present(&c.email).and_then(|m| {
                            sel(
                                "ram:EmailURIUniversalCommunication",
                                vec![ts("ram:URIID", m)],
                            )
                        }),
                    ],
                )
            }),
            sel(
                "ram:PostalTradeAddress",
                vec![
                    ts("ram:PostcodeCode", &p.address.postcode),
                    ts("ram:LineOne", &p.address.street),
                    ts("ram:CityName", &p.address.city),
                    ts("ram:CountryID", &p.address.country),
                ],
            ),
            endpoint.and_then(|ep| {
                sel(
                    "ram:URIUniversalCommunication",
                    vec![txt("ram:URIID", Some(&ep.id), &[("schemeID", &ep.scheme)])],
                )
            }),
            present(&p.vat_id).and_then(|v| {
                sel(
                    "ram:SpecifiedTaxRegistration",
                    vec![txt("ram:ID", Some(v), &[("schemeID", "VA")])],
                )
            }),
            present(&p.tax_number).filter(|_| seller).and_then(|n| {
                sel(
                    "ram:SpecifiedTaxRegistration",
                    vec![txt("ram:ID", Some(n), &[("schemeID", "FC")])],
                )
            }),
        ],
    )
}

fn cii_line(l: &En16931Line) -> Option<XmlNode> {
    sel(
        "ram:IncludedSupplyChainTradeLineItem",
        vec![
            sel(
                "ram:AssociatedDocumentLineDocument",
                vec![ts("ram:LineID", &l.id)],
            ),
            sel("ram:SpecifiedTradeProduct", vec![ts("ram:Name", &l.name)]),
            sel(
                "ram:SpecifiedLineTradeAgreement",
                vec![sel(
                    "ram:NetPriceProductTradePrice",
                    vec![ts("ram:ChargeAmount", &l.unit_price)],
                )],
            ),
            sel(
                "ram:SpecifiedLineTradeDelivery",
                vec![txt(
                    "ram:BilledQuantity",
                    Some(&l.quantity),
                    &[("unitCode", &l.unit_code)],
                )],
            ),
            sel(
                "ram:SpecifiedLineTradeSettlement",
                vec![
                    sel(
                        "ram:ApplicableTradeTax",
                        vec![
                            ts("ram:TypeCode", "VAT"),
                            ts("ram:CategoryCode", &l.vat_category),
                            t(
                                "ram:RateApplicablePercent",
                                rate_text(&l.vat_category, &l.vat_rate).as_deref(),
                            ),
                        ],
                    ),
                    sel(
                        "ram:SpecifiedTradeSettlementLineMonetarySummation",
                        vec![ts("ram:LineTotalAmount", &l.net_amount)],
                    ),
                ],
            ),
        ],
    )
}

/// CII guideline: XRechnung (default) or plain EN 16931.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Guideline {
    #[default]
    Xrechnung,
    En16931,
}

pub fn to_cii(e: &En16931Invoice, guideline: Guideline) -> String {
    let xr = guideline == Guideline::Xrechnung;
    let note = payment_terms_note(e);
    let pm = e.payment_means.as_ref();
    let has_due = !blank(e.due_date.as_deref());

    let mut doc = vec![
        ts("ram:ID", &e.invoice_number),
        ts("ram:TypeCode", &e.type_code),
        sel(
            "ram:IssueDateTime",
            vec![txt(
                "udt:DateTimeString",
                Some(&compact_date(&e.issue_date)),
                &[("format", "102")],
            )],
        ),
    ];
    doc.extend(
        e.notes
            .iter()
            .map(|n| sel("ram:IncludedNote", vec![ts("ram:Content", n)])),
    );

    let mut settlement = vec![
        t("ram:PaymentReference", pm.map(|p| p.reference.as_str())),
        ts("ram:InvoiceCurrencyCode", &e.currency),
        sel(
            "ram:SpecifiedTradeSettlementPaymentMeans",
            vec![
                ts("ram:TypeCode", payment_code(e)),
                pm.and_then(|pm| {
                    sel(
                        "ram:PayeePartyCreditorFinancialAccount",
                        vec![ts("ram:IBANID", &pm.iban)],
                    )
                }),
                pm.and_then(|pm| present(&pm.bic)).and_then(|bic| {
                    sel(
                        "ram:PayeeSpecifiedCreditorFinancialInstitution",
                        vec![ts("ram:BICID", bic)],
                    )
                }),
            ],
        ),
    ];
    settlement.extend(e.vat_breakdown.iter().map(|b| {
        sel(
            "ram:ApplicableTradeTax",
            vec![
                ts("ram:CalculatedAmount", &b.tax_amount),
                ts("ram:TypeCode", "VAT"),
                t("ram:ExemptionReason", b.exemption_reason.as_deref()),
                ts("ram:BasisAmount", &b.taxable_amount),
                ts("ram:CategoryCode", &b.category_code),
                t("ram:ExemptionReasonCode", exemption_code(&b.category_code)),
                t(
                    "ram:RateApplicablePercent",
                    rate_text(&b.category_code, &b.rate).as_deref(),
                ),
            ],
        )
    }));
    settlement.extend([
        e.service_period.as_ref().and_then(|p| {
            sel(
                "ram:BillingSpecifiedPeriod",
                vec![
                    cii_date("ram:StartDateTime", &p.start),
                    cii_date("ram:EndDateTime", &p.end),
                ],
            )
        }),
        when(has_due || note.is_some(), || {
            sel(
                "ram:SpecifiedTradePaymentTerms",
                vec![
                    when(!has_due, || t("ram:Description", note)),
                    e.due_date
                        .as_deref()
                        .filter(|_| has_due)
                        .and_then(|d| cii_date("ram:DueDateDateTime", d)),
                ],
            )
        }),
        sel(
            "ram:SpecifiedTradeSettlementHeaderMonetarySummation",
            vec![
                ts("ram:LineTotalAmount", &e.totals.line_net_total),
                ts("ram:TaxBasisTotalAmount", &e.totals.tax_exclusive),
                txt(
                    "ram:TaxTotalAmount",
                    Some(&e.totals.tax),
                    &[("currencyID", &e.currency)],
                ),
                ts("ram:GrandTotalAmount", &e.totals.tax_inclusive),
                ts("ram:DuePayableAmount", &e.totals.payable),
            ],
        ),
        present(&e.preceding_invoice).and_then(|p| {
            sel(
                "ram:InvoiceReferencedDocument",
                vec![ts("ram:IssuerAssignedID", p)],
            )
        }),
    ]);

    let mut transaction: Vec<Option<XmlNode>> = e.lines.iter().map(cii_line).collect();
    transaction.extend([
        sel(
            "ram:ApplicableHeaderTradeAgreement",
            vec![
                t("ram:BuyerReference", e.buyer_reference.as_deref()),
                cii_party("ram:SellerTradeParty", &e.seller, seller_address(e), true),
                cii_party("ram:BuyerTradeParty", &e.buyer, buyer_address(e), false),
            ],
        ),
        sel(
            "ram:ApplicableHeaderTradeDelivery",
            vec![present(&e.delivery_date).and_then(|d| {
                sel(
                    "ram:ActualDeliverySupplyChainEvent",
                    vec![cii_date("ram:OccurrenceDateTime", d)],
                )
            })],
        ),
        sel("ram:ApplicableHeaderTradeSettlement", settlement),
    ]);

    let root = el(
        "rsm:CrossIndustryInvoice",
        &[],
        vec![
            sel(
                "rsm:ExchangedDocumentContext",
                vec![
                    when(xr, || {
                        sel(
                            "ram:BusinessProcessSpecifiedDocumentContextParameter",
                            vec![ts("ram:ID", PROFILE_ID)],
                        )
                    }),
                    sel(
                        "ram:GuidelineSpecifiedDocumentContextParameter",
                        vec![ts("ram:ID", if xr { XRECHNUNG_ID } else { EN16931_ID })],
                    ),
                ],
            ),
            sel("rsm:ExchangedDocument", doc),
            sel("rsm:SupplyChainTradeTransaction", transaction),
        ],
    );
    render_xml(&root, &NS_CII)
}

#[cfg(test)]
mod tests {
    use super::super::en16931::{En16931VatBreakdown, fixtures, to_en16931};
    use super::*;

    fn fx(name: &str) -> En16931Invoice {
        to_en16931(&fixtures::issued(name)).unwrap()
    }
    fn inv() -> En16931Invoice {
        fx("invoice")
    }
    fn rc() -> En16931Invoice {
        fx("reverse-charge")
    }
    fn sb() -> En16931Invoice {
        fx("small-business")
    }
    fn cn() -> En16931Invoice {
        fx("credit-note")
    }
    fn cii(e: &En16931Invoice) -> String {
        to_cii(e, Guideline::Xrechnung)
    }

    #[track_caller]
    fn order(xml: &str, tags: &[&str]) {
        let at: Vec<usize> = tags
            .iter()
            .map(|t| xml.find(t).unwrap_or_else(|| panic!("missing {t}")))
            .collect();
        let mut sorted = at.clone();
        sorted.sort();
        assert_eq!(at, sorted, "order of {tags:?}");
    }

    // --- golden (REF xrechnung.golden.test.ts); UPDATE_GOLDEN=1 rewrites the files.

    #[test]
    fn golden_e_invoices() {
        let update = std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1");
        for name in fixtures::NAMES {
            let e = fx(name);
            assert_eq!(xrechnung_gaps(&e), Vec::<String>::new(), "{name}");
            for (kind, xml) in [("ubl", to_ubl(&e)), ("cii", cii(&e))] {
                let path = fixtures::dir().join(format!("{name}.{kind}.xml"));
                if update {
                    std::fs::write(&path, &xml).unwrap();
                }
                let golden = std::fs::read_to_string(&path).unwrap();
                assert!(
                    xml == golden,
                    "{name}.{kind}.xml differs from the golden file"
                );
            }
        }
    }

    // --- toUbl

    #[test]
    fn ubl_invoice_root_bt1_bt3_and_schema_order() {
        let x = to_ubl(&inv());
        assert!(x.contains(
            r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2""#
        ));
        assert!(x.contains("<cbc:ID>RE-2026-0001</cbc:ID>"));
        assert!(x.contains("<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>"));
        order(
            &x,
            &[
                "<cbc:CustomizationID>",
                "<cbc:ProfileID>",
                "<cbc:ID>",
                "<cbc:IssueDate>",
                "<cbc:DueDate>",
                "<cbc:InvoiceTypeCode>",
                "<cbc:DocumentCurrencyCode>",
                "<cbc:BuyerReference>",
                "<cac:InvoicePeriod>",
                "<cac:AccountingSupplierParty>",
                "<cac:AccountingCustomerParty>",
                "<cac:PaymentMeans>",
                "<cac:TaxTotal>",
                "<cac:LegalMonetaryTotal>",
                "<cac:InvoiceLine>",
            ],
        );
        assert!(x.contains(r#"<cbc:InvoicedQuantity unitCode="HUR">7.5</cbc:InvoicedQuantity>"#));
    }

    #[test]
    fn ubl_credit_note_root_billing_reference_no_root_due_date() {
        let x = to_ubl(&cn());
        assert!(x.contains(
            r#"<CreditNote xmlns="urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2""#
        ));
        assert!(x.contains("<cbc:CreditNoteTypeCode>381</cbc:CreditNoteTypeCode>"));
        assert!(x.contains("<cac:CreditNoteLine>"));
        assert!(x.contains(r#"<cbc:CreditedQuantity unitCode="HUR">"#));
        assert!(!x.contains("<cbc:DueDate>"));
        assert!(!x.contains("InvoiceLine"));
        order(
            &x,
            &[
                "<cbc:BuyerReference>",
                "<cac:InvoicePeriod>",
                "<cac:BillingReference>",
                "<cac:AccountingSupplierParty>",
            ],
        );
        assert!(x.contains("<cac:InvoiceDocumentReference>\n      <cbc:ID>RE-2026-0001</cbc:ID>"));
    }

    #[test]
    fn ubl_credit_note_due_date_in_payment_means() {
        let mut e = cn();
        e.due_date = Some("2026-12-01".into());
        e.payment_means = inv().payment_means;
        let x = to_ubl(&e);
        order(
            &x,
            &[
                "<cbc:PaymentMeansCode>58",
                "<cbc:PaymentDueDate>2026-12-01",
                "<cbc:PaymentID>",
                "<cac:PayeeFinancialAccount>",
            ],
        );
        assert!(!x.contains("<cac:PaymentTerms>"));
    }

    #[test]
    fn ubl_endpoint_schemes_tax_scheme_ids_and_contact() {
        let x = to_ubl(&inv());
        assert!(x.contains(r#"<cbc:EndpointID schemeID="EM">kai@example.com</cbc:EndpointID>"#));
        assert!(
            x.contains(r#"<cbc:EndpointID schemeID="EM">rechnung@acme.example</cbc:EndpointID>"#)
        );
        assert!(x.contains("<cbc:Telephone>+49 30 1234567</cbc:Telephone>"));
        let s = to_ubl(&sb());
        assert!(s.contains("<cbc:CompanyID>12/345/67890</cbc:CompanyID>\n        <cac:TaxScheme>\n          <cbc:ID>FC</cbc:ID>"));
        assert!(!s.contains("<cbc:ID>VAT</cbc:ID>\n        </cac:TaxScheme>\n      </cac:PartyTaxScheme>\n      <cac:PartyTaxScheme>"));
    }

    #[test]
    fn ubl_payment_means_58_with_iban_and_bic() {
        let x = to_ubl(&inv());
        assert!(x.contains("<cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>"));
        assert!(x.contains("<cbc:PaymentID>RE-2026-0001</cbc:PaymentID>"));
        assert!(x.contains("<cbc:ID>DE89370400440532013000</cbc:ID>"));
        order(
            &x,
            &[
                "<cac:FinancialInstitutionBranch>",
                "<cbc:ID>COBADEFFXXX</cbc:ID>",
            ],
        );
        assert!(!x.contains("<cac:PaymentTerms>"));
    }

    #[test]
    fn ubl_code_1_and_refund_text_without_payment() {
        let x = to_ubl(&cn());
        assert!(x.contains("<cbc:PaymentMeansCode>1</cbc:PaymentMeansCode>"));
        assert!(!x.contains("PayeeFinancialAccount"));
        assert!(x.contains("<cbc:Note>Credit note: the seller refunds the amount or offsets it against open invoices.</cbc:Note>"));
        let mut e = inv();
        e.due_date = None;
        e.payment_means = None;
        assert!(to_ubl(&e).contains("Payable on receipt."));
    }

    #[test]
    fn ubl_vatex_eu_ae_for_ae_and_reason_for_e() {
        let r = to_ubl(&rc());
        assert!(r.contains("<cbc:TaxExemptionReasonCode>VATEX-EU-AE</cbc:TaxExemptionReasonCode>"));
        assert!(r.contains("<cbc:Percent>0</cbc:Percent>"));
        assert!(r.contains(
            "<cbc:Note>Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge).</cbc:Note>"
        ));
        let s = to_ubl(&sb());
        assert!(s.contains(
            "<cbc:TaxExemptionReason>Kleinunternehmer gemäß § 19 UStG</cbc:TaxExemptionReason>"
        ));
        assert!(!s.contains("TaxExemptionReasonCode"));
    }

    fn row(category: &str, rate: &str) -> En16931VatBreakdown {
        En16931VatBreakdown {
            taxable_amount: "1.00".into(),
            tax_amount: "0.00".into(),
            category_code: category.into(),
            rate: rate.into(),
            exemption_reason: None,
        }
    }

    #[test]
    fn ubl_k_as_vatex_eu_ic_and_no_percent_for_o() {
        let mut k = inv();
        k.vat_breakdown = vec![row("K", "5")];
        assert!(to_ubl(&k).contains("VATEX-EU-IC"));
        let mut o = inv();
        o.vat_breakdown = vec![row("O", "19")];
        for l in &mut o.lines {
            l.vat_category = "O".into();
        }
        let o = to_ubl(&o);
        assert!(!o.contains("<cbc:Percent>"));
        assert!(o.contains("<cbc:TaxExemptionReasonCode>VATEX-EU-O</cbc:TaxExemptionReasonCode>"));
    }

    #[test]
    fn tax_number_as_bt29_for_seller_without_vat_id() {
        let s = to_ubl(&sb());
        order(
            &s,
            &[
                r#"<cbc:EndpointID schemeID="EM">kai@"#,
                "<cac:PartyIdentification>\n        <cbc:ID>12/345/67890</cbc:ID>",
                "<cac:PostalAddress>",
            ],
        );
        assert!(!to_ubl(&inv()).contains("<cac:PartyIdentification>"));
        assert!(cii(&sb()).contains(
            "<ram:SellerTradeParty>\n        <ram:ID>12/345/67890</ram:ID>\n        <ram:Name>"
        ));
        assert!(!cii(&inv()).contains("<ram:SellerTradeParty>\n        <ram:ID>"));
    }

    #[test]
    fn no_tax_number_for_the_buyer() {
        let mut e = inv();
        e.buyer.tax_number = Some("99/999/99999".into());
        assert!(!to_ubl(&e).contains("99/999/99999"));
        assert!(!cii(&e).contains("99/999/99999"));
    }

    #[test]
    fn omits_optional_elements_with_blank_text() {
        let mut e = inv();
        e.payment_means.as_mut().unwrap().reference = String::new();
        assert!(!to_ubl(&e).contains("<cbc:PaymentID"));
    }

    #[test]
    fn line_and_breakdown_rates_written_the_same_way() {
        let mut e = inv();
        for l in &mut e.lines {
            l.vat_rate = "19.00".into();
        }
        let x = to_ubl(&e);
        assert!(!x.contains("19.00</cbc:Percent>"));
        assert!(x.contains("<cbc:Percent>19</cbc:Percent>"));
    }

    #[test]
    fn amounts_copied_and_tax_total_is_the_breakdown_sum() {
        let e = inv();
        let x = to_ubl(&e);
        for v in [
            &e.totals.line_net_total,
            &e.totals.tax,
            &e.totals.tax_inclusive,
            &e.totals.payable,
        ] {
            assert!(x.contains(&format!(r#"currencyID="EUR">{v}<"#)));
        }
        for l in &e.lines {
            assert!(x.contains(&format!(
                r#"<cbc:PriceAmount currencyID="EUR">{}<"#,
                l.unit_price
            )));
        }
        let cents = |s: &str| (s.parse::<f64>().unwrap() * 100.0).round() as i64;
        let sum: i64 = e.vat_breakdown.iter().map(|b| cents(&b.tax_amount)).sum();
        assert_eq!(sum, cents(&e.totals.tax));
        assert!(x.contains(&format!(
            r#"<cbc:TaxAmount currencyID="EUR">{}</cbc:TaxAmount>"#,
            e.totals.tax
        )));
    }

    #[test]
    fn escapes_special_characters_in_text() {
        let mut e = inv();
        e.lines[0].name = r#"R&D <alpha> "x""#.into();
        assert!(to_ubl(&e).contains("<cbc:Name>R&amp;D &lt;alpha&gt; &quot;x&quot;</cbc:Name>"));
        e.lines[0].name = "A&B".into();
        assert!(cii(&e).contains("<ram:Name>A&amp;B</ram:Name>"));
    }

    // --- toCii

    #[test]
    fn cii_xrechnung_guideline_and_business_process_by_default() {
        let x = cii(&inv());
        assert!(x.contains(
            "<ram:ID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</ram:ID>"
        ));
        assert!(x.contains("<ram:ID>urn:fdc:peppol.eu:2017:poacc:billing:01:1.0</ram:ID>"));
        assert!(x.contains("<ram:TypeCode>380</ram:TypeCode>"));
        assert!(x.contains(r#"<udt:DateTimeString format="102">20261026</udt:DateTimeString>"#));
        order(
            &x,
            &[
                "ExchangedDocumentContext>",
                "ExchangedDocument>",
                "IncludedSupplyChainTradeLineItem>",
                "ApplicableHeaderTradeAgreement>",
                "ApplicableHeaderTradeDelivery",
                "ApplicableHeaderTradeSettlement>",
                "<ram:PaymentReference>",
                "<ram:InvoiceCurrencyCode>",
                "SpecifiedTradeSettlementPaymentMeans>",
                "<ram:CalculatedAmount>",
                "<ram:BillingSpecifiedPeriod>",
                "<ram:SpecifiedTradePaymentTerms>",
                "SpecifiedTradeSettlementHeaderMonetarySummation>",
            ],
        );
    }

    #[test]
    fn cii_plain_en16931_guideline_without_business_process() {
        let x = to_cii(&inv(), Guideline::En16931);
        assert!(x.contains("<ram:ID>urn:cen.eu:en16931:2017</ram:ID>"));
        assert!(!x.contains("BusinessProcess"));
        assert!(!x.contains("xrechnung"));
    }

    #[test]
    fn cii_parties_tax_registrations_and_payment_means() {
        let x = cii(&inv());
        assert!(x.contains(r#"<ram:ID schemeID="VA">DE123456789</ram:ID>"#));
        assert!(x.contains(r#"<ram:URIID schemeID="EM">kai@example.com</ram:URIID>"#));
        assert!(x.contains("<ram:IBANID>DE89370400440532013000</ram:IBANID>"));
        assert!(x.contains("<ram:BICID>COBADEFFXXX</ram:BICID>"));
        assert!(cii(&sb()).contains(r#"<ram:ID schemeID="FC">12/345/67890</ram:ID>"#));
    }

    #[test]
    fn cii_credit_notes() {
        let x = cii(&cn());
        assert!(x.contains("<ram:TypeCode>381</ram:TypeCode>"));
        assert!(x.contains("<ram:IssuerAssignedID>RE-2026-0001</ram:IssuerAssignedID>"));
        assert!(x.contains("<ram:TypeCode>1</ram:TypeCode>"));
        assert!(x.contains("<ram:Description>Credit note: the seller refunds the amount or offsets it against open invoices.</ram:Description>"));
        assert!(!x.contains("DueDateDateTime"));
    }

    #[test]
    fn cii_exemption_reason_and_code() {
        assert!(
            cii(&rc()).contains("<ram:ExemptionReasonCode>VATEX-EU-AE</ram:ExemptionReasonCode>")
        );
        assert!(cii(&sb()).contains(
            "<ram:ExemptionReason>Kleinunternehmer gemäß § 19 UStG</ram:ExemptionReason>"
        ));
    }

    #[test]
    fn cii_delivery_event_only_with_a_delivery_date() {
        assert!(cii(&inv()).contains("<ram:ApplicableHeaderTradeDelivery/>"));
        let mut e = inv();
        e.delivery_date = Some("2026-10-20".into());
        assert!(cii(&e).contains("<ram:ActualDeliverySupplyChainEvent>"));
    }

    // --- electronicAddress

    #[test]
    fn electronic_address_reads_schemes_emails_and_leitweg_ids() {
        let a = |s: &str, i: &str| Some(addr(s, i));
        assert_eq!(
            electronic_address("0204:04011000-12345-34"),
            a("0204", "04011000-12345-34")
        );
        assert_eq!(electronic_address("EM:a@b.example"), a("EM", "a@b.example"));
        assert_eq!(electronic_address("a@b.example"), a("EM", "a@b.example"));
        assert_eq!(
            electronic_address("04011000-12345-34"),
            a("0204", "04011000-12345-34")
        );
        assert_eq!(
            electronic_address("991-01234-44"),
            a("0204", "991-01234-44")
        );
        assert_eq!(electronic_address("whatever"), None);
    }

    #[test]
    fn falls_back_to_contact_email_and_leitweg_id() {
        let mut e = inv();
        e.seller.electronic_address = None;
        e.buyer.electronic_address = None;
        e.buyer_reference = Some("04011000-12345-34".into());
        let x = to_ubl(&e);
        assert!(x.contains(r#"<cbc:EndpointID schemeID="EM">kai@example.com</cbc:EndpointID>"#));
        assert!(
            x.contains(r#"<cbc:EndpointID schemeID="0204">04011000-12345-34</cbc:EndpointID>"#)
        );
        assert_eq!(xrechnung_gaps(&e), Vec::<String>::new());
    }

    // --- xrechnungGaps

    #[test]
    fn gaps_empty_for_the_golden_fixtures() {
        for e in [inv(), rc(), sb(), cn()] {
            assert_eq!(xrechnung_gaps(&e), Vec::<String>::new());
        }
    }

    #[test]
    fn gaps_of_re_2026_0001_as_it_stands() {
        let gaps = xrechnung_gaps(&fx("RE-2026-0001")).join("\n");
        assert!(gaps.contains("BT-10"));
        assert!(gaps.contains("phone"));
        assert!(gaps.contains("BT-49"));
        assert!(!gaps.contains("BT-34"));
    }

    #[test]
    fn gaps_seller_without_vat_id_or_tax_number() {
        let mut e = sb();
        e.seller.tax_number = None;
        assert!(xrechnung_gaps(&e).join("\n").contains("BR-CO-26"));
    }

    #[test]
    fn gaps_e_category_without_exemption_reason() {
        let mut e = sb();
        for b in &mut e.vat_breakdown {
            b.exemption_reason = None;
        }
        assert!(xrechnung_gaps(&e).join("\n").contains("exemption reason"));
    }

    #[test]
    fn fixture_totals_match_compute_totals() {
        use super::super::totals::compute_totals;
        let reasons = std::collections::BTreeMap::from([
            (
                "AE".to_string(),
                "Steuerschuldnerschaft des Leistungsempfängers (Reverse Charge)".to_string(),
            ),
            (
                "E".to_string(),
                "Kleinunternehmer gemäß § 19 UStG".to_string(),
            ),
        ]);
        for name in fixtures::NAMES.into_iter().chain(["RE-2026-0001"]) {
            let i = fixtures::issued(name);
            assert_eq!(
                compute_totals(&i.lines, &reasons).unwrap(),
                i.totals,
                "{name}"
            );
        }
    }
}
