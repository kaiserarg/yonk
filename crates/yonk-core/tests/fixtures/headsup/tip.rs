//! A small store.

use std::collections::HashMap;

/// An item in the cart.
pub struct Item {
    pub sku: String,
    pub price: u32,
    pub qty: u32,
}

pub enum Event {
    Added(Item),
    Removed(String),
    Cleared,
}

pub trait Pricing {
    fn price(&self, item: &Item) -> u32;
    fn discount(&self) -> u32 {
        0
    }
}

pub struct Cart {
    items: HashMap<String, Item>,
}

impl Cart {
    pub fn add(&mut self, item: Item, qty: u32) {
        let item = Item { qty, ..item };
        self.items.insert(item.sku.clone(), item);
    }

    pub fn total(&self) -> u64 {
        self.items.values().map(|i| u64::from(i.price * i.qty)).sum()
    }
}
