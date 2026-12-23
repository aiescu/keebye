//! What the Account page says about the plan: what the account has, until when,
//! and the one thing to do about it. Pure: the shell reads the entitlement, the
//! time of the last check and the billing answer; the page turns the result into
//! words and dates.
//!
//! The entitlement decides what may be used. The billing answer only adds the
//! name of the plan, its price and its next date, and never unlocks anything.

use crate::insights::days_from_civil;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// So long before the last check runs out, the page asks for a new one. Online,
/// Keebye checks every ten minutes, so this is reached only without internet.
const CHECK_SOON_MS: i64 = 2 * 24 * 60 * 60 * 1000;

/// The page asks for the plan and its billing details at once. Answers this
/// close together count as equally new.
const SAME_MOMENT_MS: i64 = 60 * 1000;

/// How often a plan is paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Term {
    Month,
    Year,
    Lifetime,
}

/// A price as the service states it, in whole units of its currency.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub amount: f64,
    /// ISO 4217, upper case.
    pub currency: String,
}

/// The paid plan behind the account, reduced to what the page shows. No card,
/// no customer number and no invoice is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    #[serde(default)]
    pub term: Option<Term>,
    #[serde(default)]
    pub price: Option<Price>,
    /// The next payment, or the end if `ends` is set.
    #[serde(default)]
    pub date_ms: Option<i64>,
    #[serde(default)]
    pub ends: bool,
    #[serde(default)]
    pub trial: bool,
}

/// The last usable answer of the billing service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Billing {
    /// When it arrived, by this computer's clock.
    pub answered_at_ms: i64,
    #[serde(default)]
    pub subscription: Option<Subscription>,
    #[serde(default)]
    pub payment_due: bool,
}

/// What this computer knows about the account.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    pub signed_in: bool,
    /// The account has Pro, whether or not it can be used right now.
    pub pro: bool,
    /// Pro can be used right now.
    pub usable: bool,
    /// The last time the server confirmed the plan, Free or Pro.
    pub verified_at_ms: Option<i64>,
    /// Until when that confirmation unlocks Pro.
    pub proof_until_ms: Option<i64>,
    pub billing: Option<&'a Billing>,
    pub now_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    SignedOut,
    Free,
    /// Pro, and how it is paid is not known.
    Pro,
    Monthly,
    Yearly,
    Lifetime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    /// Paid from `date_ms` on.
    Trial,
    /// Cancelled, and still there until `date_ms`.
    Ends,
    PaymentDue,
    /// The account has Pro, but this computer has to check it first.
    Paused,
}

/// How urgent the next online check of the plan is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Fine,
    Soon,
    Needed,
}

/// The one button of the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    SignIn,
    Upgrade,
    Manage,
    UpdatePayment,
    CheckPlan,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AccountPlan {
    pub plan: Plan,
    pub status: Status,
    pub action: Action,
    pub check: Check,
    pub date_ms: Option<i64>,
    pub price: Option<Price>,
    /// Without internet Pro works until then.
    pub pro_until_ms: Option<i64>,
    pub verified_at_ms: Option<i64>,
}

/// The billing answer in the app's own words. `None` if it says nothing about
/// Keebye: an older server, or the plan of another app on the same account.
/// Fields that are missing or unknown are left out and never an error.
pub fn read_billing(answer: &Value, now_ms: i64) -> Option<Billing> {
    let row = answer.get("subscription")?;
    let mut billing = Billing {
        answered_at_ms: now_ms,
        subscription: None,
        payment_due: answer.get("paymentActionRequired") == Some(&Value::Bool(true)),
    };
    if row.is_null() {
        return Some(billing);
    }
    if !row.is_object() || row.get("appContext").is_some_and(|app| app != "keebye") {
        return None;
    }
    match row.get("status").and_then(Value::as_str) {
        Some("active") => billing.subscription = Some(read_subscription(row, false)),
        Some("trialing") => billing.subscription = Some(read_subscription(row, true)),
        Some("past_due" | "unpaid") => billing.payment_due = true,
        // Over, or never begun.
        _ => {}
    }
    Some(billing)
}

fn read_subscription(row: &Value, trial: bool) -> Subscription {
    let term = match row.get("interval").and_then(Value::as_str) {
        Some("month") => Some(Term::Month),
        Some("year") => Some(Term::Year),
        Some("lifetime") => Some(Term::Lifetime),
        _ => None,
    };
    let time = |name: &str| row.get(name).and_then(time_ms);
    let end = time("cancelAt").or_else(|| time("paidUntil"));
    let ends = term != Some(Term::Lifetime)
        && (end.is_some() || row.get("cancelAtPeriodEnd") == Some(&Value::Bool(true)));
    let next = if trial { time("trialEnd") } else { None };
    Subscription {
        term,
        price: read_price(row),
        date_ms: (term != Some(Term::Lifetime))
            .then(|| end.or(next).or_else(|| time("currentPeriodEnd")))
            .flatten(),
        ends,
        trial,
    }
}

/// The service counts in the smallest unit of a currency. Most have a hundred
/// of them; the payment provider lists the ones that do not.
fn read_price(row: &Value) -> Option<Price> {
    let units = row.get("amount")?.as_i64().filter(|units| *units > 0)?;
    let currency = row.get("currency")?.as_str()?.to_ascii_uppercase();
    if currency.len() != 3 || !currency.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let unit = match currency.as_str() {
        "BIF" | "CLP" | "DJF" | "GNF" | "JPY" | "KMF" | "KRW" | "MGA" | "PYG" | "RWF" | "VND"
        | "VUV" | "XAF" | "XOF" | "XPF" => 1.0,
        "BHD" | "JOD" | "KWD" | "OMR" | "TND" => 1000.0,
        _ => 100.0,
    };
    Some(Price {
        amount: units as f64 / unit,
        currency,
    })
}

pub fn account_plan(facts: Facts) -> AccountPlan {
    let mut said = AccountPlan {
        plan: Plan::Free,
        status: Status::Active,
        action: Action::Upgrade,
        check: Check::Fine,
        date_ms: None,
        price: None,
        pro_until_ms: None,
        verified_at_ms: None,
    };
    if !facts.signed_in {
        said.plan = Plan::SignedOut;
        said.action = Action::SignIn;
        return said;
    }
    said.verified_at_ms = facts.verified_at_ms;

    // Two answers can disagree for a moment. The newer one is right.
    let newer = facts.billing.filter(|billing| {
        facts.verified_at_ms <= Some(billing.answered_at_ms.saturating_add(SAME_MOMENT_MS))
    });
    let due = if facts.pro { newer } else { facts.billing }.is_some_and(|b| b.payment_due);
    let subscription = if facts.pro { facts.billing } else { newer }
        .and_then(|billing| billing.subscription.as_ref());
    if !facts.pro && !due && subscription.is_none() {
        return said;
    }

    said.plan = match subscription.and_then(|s| s.term) {
        Some(Term::Month) => Plan::Monthly,
        Some(Term::Year) => Plan::Yearly,
        Some(Term::Lifetime) => Plan::Lifetime,
        None => Plan::Pro,
    };
    said.action = Action::Manage;
    if let Some(subscription) = subscription {
        said.price = subscription.price.clone();
        // An answer from last month knows nothing about the next date.
        said.date_ms = subscription.date_ms.filter(|date| *date > facts.now_ms);
        if subscription.ends {
            said.status = Status::Ends;
        } else if subscription.trial {
            said.status = Status::Trial;
        }
    }
    if facts.pro {
        said.pro_until_ms = facts.proof_until_ms;
        said.check = match facts.proof_until_ms {
            _ if !facts.usable => Check::Needed,
            Some(until) if until - facts.now_ms <= CHECK_SOON_MS => Check::Soon,
            _ => Check::Fine,
        };
    }
    if due {
        said.status = Status::PaymentDue;
        said.action = Action::UpdatePayment;
    } else if !facts.usable {
        said.status = Status::Paused;
        said.action = Action::CheckPlan;
        said.check = Check::Needed;
    }
    said
}

/// `2027-03-14T09:26:53.000Z` as Unix milliseconds, to the second. The service
/// writes every time in UTC; anything else is no time.
fn time_ms(value: &Value) -> Option<i64> {
    let text = value.as_str()?.strip_suffix('Z')?;
    let (date, clock) = text.split_once('T')?;
    let numbers = |text: &str, separator: char| -> Option<[u32; 3]> {
        let parts: Option<Vec<u32>> = text.split(separator).map(|p| p.parse().ok()).collect();
        parts?.try_into().ok()
    };
    let [year, month, day] = numbers(date, '-')?;
    let [hour, minute, second] = numbers(clock.split('.').next()?, ':')?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year as i32, month, day);
    Some((days * 86_400 + i64::from(hour * 3600 + minute * 60 + second)) * 1000)
}

/// What someone with Pro reads while its proof is out of date.
pub const PRO_PAUSED: &str =
    "Pro is paused until Keebye has checked your plan. Connect to the internet and open Account.";

/// Why a Pro feature does not run: `needs` for an account without Pro. Someone
/// who has it needs a check and is not sent to the price list.
pub fn refusal(needs: &'static str, check_due: bool) -> &'static str {
    if check_due {
        PRO_PAUSED
    } else {
        needs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DAY: i64 = 24 * 60 * 60 * 1000;
    /// 2026-12-23T12:00:00Z
    const NOW: i64 = 1_798_027_200_000;
    /// 2027-03-14T09:26:53Z
    const RENEWS: i64 = 1_805_016_413_000;

    fn row(more: Value) -> Value {
        let mut row = json!({
            "id": "sub-row", "userId": "user-123", "appContext": "keebye",
            "stripeCustomerId": "cus_1", "stripeSubscriptionId": "sub_1",
            "status": "active", "cancelAtPeriodEnd": false, "cancelAt": null,
            "currentPeriodEnd": "2027-03-14T09:26:53.000Z",
            "amount": 15999, "currency": "usd", "interval": "year",
            "cardBrand": "visa", "cardLast4": "4242", "somethingNew": { "a": 1 },
        });
        for (key, value) in more.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    }

    fn billing(more: Value) -> Billing {
        read_billing(&json!({ "subscription": row(more), "user": {} }), NOW).unwrap()
    }

    fn usd(amount: f64) -> Option<Price> {
        Some(Price {
            amount,
            currency: "USD".into(),
        })
    }

    #[test]
    fn a_yearly_plan_is_read_and_nothing_private_is_kept() {
        let kept = billing(json!({}));
        assert_eq!(
            kept,
            Billing {
                answered_at_ms: NOW,
                payment_due: false,
                subscription: Some(Subscription {
                    term: Some(Term::Year),
                    price: usd(159.99),
                    date_ms: Some(RENEWS),
                    ends: false,
                    trial: false,
                }),
            }
        );
        let saved = serde_json::to_string(&kept).unwrap();
        for private in ["cus_1", "sub_1", "user-123", "visa", "4242"] {
            assert!(!saved.contains(private), "{private}");
        }
        assert_eq!(serde_json::from_str::<Billing>(&saved).unwrap(), kept);
    }

    #[test]
    fn terms_dates_and_ends_are_read_from_the_row() {
        let ends = 1_800_000_000_000; // 2027-01-15T08:00:00Z
        for (name, more, term, date_ms, is_end, trial) in [
            (
                "monthly",
                json!({ "interval": "month" }),
                Some(Term::Month),
                Some(RENEWS),
                false,
                false,
            ),
            (
                "lifetime has no date",
                json!({ "interval": "lifetime" }),
                Some(Term::Lifetime),
                None,
                false,
                false,
            ),
            (
                "an unknown term",
                json!({ "interval": "pass-90" }),
                None,
                Some(RENEWS),
                false,
                false,
            ),
            (
                "cancelled",
                json!({ "cancelAtPeriodEnd": true }),
                Some(Term::Year),
                Some(RENEWS),
                true,
                false,
            ),
            (
                "cancelled for a day",
                json!({ "cancelAt": "2027-01-15T08:00:00.000Z" }),
                Some(Term::Year),
                Some(ends),
                true,
                false,
            ),
            (
                "paid until",
                json!({ "paidUntil": "2027-01-15T08:00:00.000Z" }),
                Some(Term::Year),
                Some(ends),
                true,
                false,
            ),
            (
                "trial",
                json!({ "status": "trialing", "trialEnd": "2027-01-15T08:00:00.000Z" }),
                Some(Term::Year),
                Some(ends),
                false,
                true,
            ),
            (
                "no usable date",
                json!({ "currentPeriodEnd": "soon" }),
                Some(Term::Year),
                None,
                false,
                false,
            ),
            (
                "a number for a date",
                json!({ "currentPeriodEnd": 5 }),
                Some(Term::Year),
                None,
                false,
                false,
            ),
        ] {
            let read = billing(more).subscription.unwrap();
            assert_eq!(
                (read.term, read.date_ms, read.ends, read.trial),
                (term, date_ms, is_end, trial),
                "{name}"
            );
        }
    }

    #[test]
    fn prices_are_shown_only_as_the_service_states_them() {
        for (more, price) in [
            (json!({ "amount": 1999 }), usd(19.99)),
            (
                json!({ "amount": 2500, "currency": "jpy" }),
                Some(Price {
                    amount: 2500.0,
                    currency: "JPY".into(),
                }),
            ),
            (
                json!({ "amount": 7500, "currency": "kwd" }),
                Some(Price {
                    amount: 7.5,
                    currency: "KWD".into(),
                }),
            ),
            (json!({ "amount": 0 }), None),
            (json!({ "amount": -5 }), None),
            (json!({ "amount": null }), None),
            (json!({ "amount": "1999" }), None),
            (json!({ "currency": null }), None),
            (json!({ "currency": "dollars" }), None),
        ] {
            assert_eq!(
                billing(more.clone()).subscription.unwrap().price,
                price,
                "{more}"
            );
        }
    }

    #[test]
    fn an_answer_that_is_not_about_keebye_is_no_answer() {
        for answer in [
            json!({}),
            json!(null),
            json!([]),
            json!({ "success": false, "error": "Stripe is not configured" }),
            json!({ "subscription": "active" }),
            json!({ "subscription": row(json!({ "appContext": "geekbye" })) }),
        ] {
            assert_eq!(read_billing(&answer, NOW), None, "{answer}");
        }
        // Without a plan it is still an answer.
        let none = read_billing(&json!({ "subscription": null, "user": {} }), NOW).unwrap();
        assert_eq!((none.subscription, none.payment_due), (None, false));
        // A plan that is over is no plan.
        for status in [
            "canceled",
            "expired",
            "incomplete",
            "incomplete_expired",
            "paused",
            "new",
        ] {
            let over = billing(json!({ "status": status }));
            assert_eq!(
                (over.subscription, over.payment_due),
                (None, false),
                "{status}"
            );
        }
    }

    #[test]
    fn a_missed_payment_is_read_from_either_form() {
        for answer in [
            json!({ "subscription": null, "paymentActionRequired": true }),
            json!({ "subscription": row(json!({ "status": "past_due" })) }),
            json!({ "subscription": row(json!({ "status": "unpaid" })) }),
        ] {
            assert!(read_billing(&answer, NOW).unwrap().payment_due, "{answer}");
        }
    }

    #[test]
    fn times_are_read_in_utc_only() {
        for (text, ms) in [
            ("1970-01-01T00:00:00.000Z", Some(0)),
            ("2027-03-14T09:26:53.589Z", Some(RENEWS)),
            ("2027-03-14T09:26:53Z", Some(RENEWS)),
            ("2027-03-14T09:26:53+02:00", None),
            ("2027-13-14T09:26:53Z", None),
            ("2027-03-14", None),
            ("", None),
            ("éééééééééééééééééééé", None),
        ] {
            assert_eq!(time_ms(&json!(text)), ms, "{text}");
        }
    }

    fn pro<'a>(billing: Option<&'a Billing>) -> Facts<'a> {
        Facts {
            signed_in: true,
            pro: true,
            usable: true,
            verified_at_ms: Some(NOW - 60_000),
            proof_until_ms: Some(NOW + 7 * DAY - 60_000),
            billing,
            now_ms: NOW,
        }
    }

    fn free<'a>(billing: Option<&'a Billing>) -> Facts<'a> {
        Facts {
            pro: false,
            usable: false,
            proof_until_ms: None,
            ..pro(billing)
        }
    }

    #[test]
    fn every_state_of_the_account_has_one_name_and_one_action() {
        let yearly = billing(json!({}));
        let monthly = billing(json!({ "interval": "month", "amount": 1999 }));
        let lifetime = billing(json!({ "interval": "lifetime", "amount": 19999 }));
        let ends = billing(json!({ "cancelAtPeriodEnd": true }));
        let trial =
            billing(json!({ "status": "trialing", "trialEnd": "2027-03-14T09:26:53.000Z" }));
        let due = read_billing(
            &json!({ "subscription": null, "paymentActionRequired": true }),
            NOW,
        )
        .unwrap();
        let none = read_billing(&json!({ "subscription": null }), NOW).unwrap();
        for (name, facts, plan, status, action, date) in [
            (
                "signed out",
                Facts::default(),
                Plan::SignedOut,
                Status::Active,
                Action::SignIn,
                None,
            ),
            (
                "free",
                free(Some(&none)),
                Plan::Free,
                Status::Active,
                Action::Upgrade,
                None,
            ),
            (
                "free, never asked",
                free(None),
                Plan::Free,
                Status::Active,
                Action::Upgrade,
                None,
            ),
            (
                "monthly",
                pro(Some(&monthly)),
                Plan::Monthly,
                Status::Active,
                Action::Manage,
                Some(RENEWS),
            ),
            (
                "yearly",
                pro(Some(&yearly)),
                Plan::Yearly,
                Status::Active,
                Action::Manage,
                Some(RENEWS),
            ),
            (
                "lifetime",
                pro(Some(&lifetime)),
                Plan::Lifetime,
                Status::Active,
                Action::Manage,
                None,
            ),
            (
                "ends",
                pro(Some(&ends)),
                Plan::Yearly,
                Status::Ends,
                Action::Manage,
                Some(RENEWS),
            ),
            (
                "trial",
                pro(Some(&trial)),
                Plan::Yearly,
                Status::Trial,
                Action::Manage,
                Some(RENEWS),
            ),
            (
                "pro, never asked",
                pro(None),
                Plan::Pro,
                Status::Active,
                Action::Manage,
                None,
            ),
            (
                "pro, the service knows no plan",
                pro(Some(&none)),
                Plan::Pro,
                Status::Active,
                Action::Manage,
                None,
            ),
            (
                "payment due",
                free(Some(&due)),
                Plan::Pro,
                Status::PaymentDue,
                Action::UpdatePayment,
                None,
            ),
            (
                "payment due before the plan was read again",
                pro(Some(&due)),
                Plan::Pro,
                Status::PaymentDue,
                Action::UpdatePayment,
                None,
            ),
            (
                "check overdue",
                Facts {
                    usable: false,
                    ..pro(Some(&yearly))
                },
                Plan::Yearly,
                Status::Paused,
                Action::CheckPlan,
                Some(RENEWS),
            ),
            (
                "check overdue, never asked",
                Facts {
                    usable: false,
                    ..pro(None)
                },
                Plan::Pro,
                Status::Paused,
                Action::CheckPlan,
                None,
            ),
        ] {
            let said = account_plan(facts);
            assert_eq!(
                (said.plan, said.status, said.action, said.date_ms),
                (plan, status, action, date),
                "{name}"
            );
        }
        assert_eq!(account_plan(pro(Some(&monthly))).price, usd(19.99));
        assert_eq!(account_plan(free(Some(&yearly))).price, usd(159.99));
    }

    #[test]
    fn someone_who_pays_is_never_offered_a_purchase() {
        // Bought a minute ago: the service knows it, the app's plan check is older.
        let bought = billing(json!({}));
        let said = account_plan(free(Some(&bought)));
        assert_eq!(
            (said.plan, said.status, said.action),
            (Plan::Yearly, Status::Paused, Action::CheckPlan)
        );
        // The plan check is newer than the kept answer: that plan has ended.
        let old = Billing {
            answered_at_ms: NOW - DAY,
            ..bought
        };
        let said = account_plan(free(Some(&old)));
        assert_eq!((said.plan, said.action), (Plan::Free, Action::Upgrade));
        assert_eq!((said.date_ms, said.price), (None, None));
    }

    #[test]
    fn an_old_missed_payment_gives_way_to_a_newer_plan_check() {
        let due = Billing {
            answered_at_ms: NOW - DAY,
            subscription: None,
            payment_due: true,
        };
        assert_eq!(account_plan(pro(Some(&due))).status, Status::Active);
        // For a Free account it stays: nothing newer says that it was paid.
        assert_eq!(account_plan(free(Some(&due))).action, Action::UpdatePayment);
    }

    #[test]
    fn two_answers_of_the_same_minute_count_as_one() {
        // The page asks for both at once, and either may arrive first.
        let due = Billing {
            answered_at_ms: NOW - 61_000,
            subscription: None,
            payment_due: true,
        };
        assert_eq!(account_plan(pro(Some(&due))).status, Status::PaymentDue);
        let bought = Billing {
            answered_at_ms: NOW - 61_000,
            ..billing(json!({}))
        };
        assert_eq!(account_plan(free(Some(&bought))).plan, Plan::Yearly);
    }

    #[test]
    fn a_date_that_has_passed_is_not_promised() {
        let old = billing(json!({ "currentPeriodEnd": "2026-12-20T00:00:00.000Z" }));
        let said = account_plan(pro(Some(&old)));
        assert_eq!(
            (said.plan, said.status, said.date_ms),
            (Plan::Yearly, Status::Active, None)
        );
        let ended = billing(
            json!({ "currentPeriodEnd": "2026-12-20T00:00:00.000Z", "cancelAtPeriodEnd": true }),
        );
        let said = account_plan(pro(Some(&ended)));
        assert_eq!((said.status, said.date_ms), (Status::Ends, None));
    }

    #[test]
    fn the_check_becomes_urgent_two_days_before_it_runs_out() {
        for (left, usable, check) in [
            (7 * DAY, true, Check::Fine),
            (2 * DAY + 1, true, Check::Fine),
            (2 * DAY, true, Check::Soon),
            (1, true, Check::Soon),
            (0, false, Check::Needed),
            (-DAY, false, Check::Needed),
        ] {
            let said = account_plan(Facts {
                usable,
                proof_until_ms: Some(NOW + left),
                ..pro(None)
            });
            assert_eq!(said.check, check, "{left}");
            assert_eq!(said.pro_until_ms, Some(NOW + left));
        }
        // Free needs no check, and an override without a proof has no date.
        assert_eq!(account_plan(free(None)).check, Check::Fine);
        assert_eq!(account_plan(free(None)).pro_until_ms, None);
        let said = account_plan(Facts {
            proof_until_ms: None,
            ..pro(None)
        });
        assert_eq!((said.check, said.pro_until_ms), (Check::Fine, None));
    }

    #[test]
    fn someone_who_has_pro_is_sent_to_the_check_and_not_to_the_price() {
        let needs = "Terminals need Keebye Pro.";
        assert_eq!(refusal(needs, false), needs);
        let paused = refusal(needs, true);
        assert!(paused.contains("paused") && paused.contains("open Account"));
        assert!(!paused.contains("need"), "{paused}");
    }
}
