//! Payment cards (the Mac's Cards.swift): the number, the name on it and its expiry, kept in the
//! keyring, never the security code. Offered under a card box and saved after a checkout is sent,
//! only once turned on (Settings › Privacy), only on https pages, never in a private or an
//! agent's tab (login_said sees to those). A list shows the brand, last four digits and expiry,
//! read without the secret; a card itself is read only when picked.

use crate::{secrets, Browser, Item, NO_CANCEL, WORLD};
use std::{cell::RefCell, rc::Rc};
use webkit::prelude::*;

/// The keyring "site" cards are kept under: no page has it.
const SITE: &str = "search:card";

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Card {
    number: String,
    name: String,
    month: u32,
    year: u32,
}

/// The check digit every card number carries last.
fn luhn(digits: &str) -> bool {
    let sum: u32 = digits.chars().rev().filter_map(|c| c.to_digit(10)).enumerate().map(|(i, d)| if i % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { d }).sum();
    (12..=19).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) && sum.is_multiple_of(10)
}

fn brand(digits: &str) -> &'static str {
    let first = |n: usize| digits.get(..n).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    match (first(1), first(2), first(3), first(4)) {
        (4, ..) => "Visa",
        (_, 51..=55, ..) | (.., 2221..=2720) => "Mastercard",
        (_, 34 | 37, ..) => "American Express",
        (.., 6011) | (_, 65, ..) | (_, _, 644..=649, _) => "Discover",
        (_, 36 | 38, ..) | (_, _, 300..=305, _) => "Diners Club",
        (.., 3528..=3589) => "JCB",
        (_, 62, ..) => "UnionPay",
        _ => "Card",
    }
}

/// What the list says of a card: "Visa •••• 4242 · 12/27".
fn label(card: &Card) -> String {
    format!("{} •••• {} · {:02}/{:02}", brand(&card.number), &card.number[card.number.len().saturating_sub(4)..], card.month, card.year % 100)
}

/// A card as a page sent it: its expiry from one box ("12/27", "12 / 2027") or two.
fn sent(said: &serde_json::Value) -> Option<Card> {
    let text = |k: &str| said[k].as_str().unwrap_or("").trim().to_string();
    let number: String = text("number").chars().filter(char::is_ascii_digit).collect();
    if !luhn(&number) {
        return None;
    }
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let (month, year) = match text("exp") {
        exp if !exp.is_empty() => {
            let parts: Vec<String> = exp.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(String::from).collect();
            match parts.as_slice() {
                [m, y] => (m.clone(), y.clone()),
                [both] if both.len() == 4 || both.len() == 6 => (both[..2].to_string(), both[2..].to_string()),
                _ => return None,
            }
        }
        _ => (digits(&text("month")), digits(&text("year"))),
    };
    let (month, year): (u32, u32) = (month.parse().ok()?, year.parse().ok()?);
    let year = if year < 100 { 2000 + year } else { year };
    ((1..=12).contains(&month) && (2000..2100).contains(&year)).then(|| Card { number, name: text("name").chars().take(100).collect(), month, year })
}

/// https, or a loopback page over http in a test build, as the Mac allows.
fn secure(url: &str) -> bool {
    url.starts_with("https://") || (cfg!(debug_assertions) && (url.starts_with("http://localhost:") || url.starts_with("http://127.0.0.1:")))
}

impl Browser {
    /// What logins.js says of a card box or a card sent; nothing unless cards are turned on.
    pub fn card_said(self: &Rc<Self>, view: &webkit::WebView, said: &serde_json::Value) {
        let page = view.uri().map(|u| u.to_string()).unwrap_or_default();
        if !self.settings.borrow().cards || !secure(&page) {
            return;
        }
        if let Some(spot) = said.get("payment") {
            // A box in a frame: the frame's site must be as safe as the page's.
            if spot["origin"].as_str().is_some_and(|o| !secure(&format!("{o}/"))) {
                return;
            }
            return self.cards_under(view, spot, page);
        }
        if let Some(card) = sent(&said["card_sent"]) {
            let (b, shown) = (self.clone(), label(&card));
            secrets::own(SITE, move |kept| {
                if !kept.iter().any(|k| k.user == shown) {
                    b.offer_to_save_card(card);
                }
            });
        }
    }

    /// The cards kept, under the card box: picked, that one card is read (unlocking the keyring
    /// if it must) and goes to the page, still the page it was asked for from.
    fn cards_under(self: &Rc<Self>, view: &webkit::WebView, spot: &serde_json::Value, page: String) {
        let asked = Self::asked_anew();
        let (b, view, spot) = (self.clone(), view.clone(), spot.clone());
        secrets::own(SITE, move |cards| {
            if view.uri().as_deref() != Some(page.as_str()) || !Self::still_asked(asked) {
                return;
            }
            let rows: Vec<_> = cards.iter().map(|c| (c.user.clone(), "Payment card".to_string())).collect();
            let (view2, origin) = (view.clone(), spot["origin"].clone());
            Self::hang(&view, &spot, &rows, move |i| {
                let Some(card) = cards.get(i) else { return };
                let (b, view, page, origin, item) = (b.clone(), view2.clone(), page.clone(), origin.clone(), card.item.clone());
                // You first, as the Mac's Touch ID before a card (owner.rs).
                let site = crate::address::site(&page).unwrap_or_default();
                crate::owner::prove(&site, move |proven| {
                    if let Err(why) = proven {
                        return b.toast(&format!("The card wasn't filled: {why}"));
                    }
                    secrets::password(&item, move |secret| {
                        let Some(card) = secret.and_then(|s| serde_json::from_str::<Card>(&s).ok()) else { return b.toast("The keyring stayed locked") };
                        if view.uri().as_deref() == Some(page.as_str()) {
                            let fill = serde_json::to_string(&card).unwrap_or_default();
                            view.evaluate_javascript(&format!("window.__searchPayFill && window.__searchPayFill({fill}, {origin})"), Some(WORLD), None, NO_CANCEL, |_| {});
                        }
                    });
                });
            });
        });
    }

    fn offer_to_save_card(self: &Rc<Self>, card: Card) {
        let toast = adw::Toast::builder().title(format!("Save {} in the keyring?", label(&card))).button_label("Save").timeout(15).priority(adw::ToastPriority::High).build();
        let b = self.clone();
        toast.connect_button_clicked(move |_| {
            let (b, secret) = (b.clone(), serde_json::to_string(&card).unwrap_or_default());
            secrets::save(SITE, &label(&card), &secret, move |done| match done {
                Ok(()) => b.toast("Card saved"),
                Err(trouble) => b.toast(&format!("Couldn't save the card: {trouble}")),
            });
        });
        self.toasts.add_toast(toast);
    }

    pub fn show_cards(self: &Rc<Self>) {
        let b = self.clone();
        secrets::own(SITE, move |cards| {
            let cards = Rc::new(RefCell::new(cards));
            let (shown, gone) = (cards.clone(), cards);
            b.panel(
                "Payment Cards",
                "No saved cards. Turn on “Save and fill payment cards”, and a card you pay with is offered to keep",
                move |_| shown.borrow().iter().map(|c| Item { title: c.user.clone(), subtitle: "In the keyring".into(), key: c.item.clone() }).collect(),
                |_, _| {},
                Some(Rc::new(move |b: &Rc<Browser>, item: &str| {
                    gone.borrow_mut().retain(|c| c.item != item);
                    let b = b.clone();
                    secrets::delete(item, move |ok| {
                        if !ok {
                            b.toast("The card couldn't be removed");
                        }
                    });
                })),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards() {
        assert!(luhn("4242424242424242") && luhn("378282246310005") && !luhn("4242424242424241") && !luhn("1234"));
        assert_eq!((brand("4242424242424242"), brand("5555555555554444"), brand("2223003122003222"), brand("378282246310005")), ("Visa", "Mastercard", "Mastercard", "American Express"));
        let page = |exp: &str, month: &str, year: &str| serde_json::json!({ "number": "4242 4242 4242 4242", "name": "Ada L", "exp": exp, "month": month, "year": year });
        let want = Card { number: "4242424242424242".into(), name: "Ada L".into(), month: 3, year: 2027 };
        assert_eq!(sent(&page("03/27", "", "")), Some(want));
        assert_eq!(sent(&page("03 / 2027", "", "")).map(|c| c.year), Some(2027));
        assert_eq!(sent(&page("0327", "", "")).map(|c| c.month), Some(3));
        assert_eq!(sent(&page("", "3", "2027")).map(|c| (c.month, c.year)), Some((3, 2027)));
        assert_eq!(sent(&page("13/27", "", "")), None);
        assert_eq!(label(&sent(&page("03/27", "", "")).unwrap()), "Visa •••• 4242 · 03/27");
        assert!(secure("https://shop.example/") && !secure("http://shop.example/"));
    }
}
