//! A small store.

use std::collections::HashMap;

/// An item in the cart.
pub struct Item {
    pub sku: String,
    pub price: u32,
}

pub enum Event {
    Added(Item),
    Removed(String),
}

pub trait Pricing {
    fn price(&self, item: &Item) -> u32;
}

pub struct Cart {
    items: HashMap<String, Item>,
}

impl Cart {
    pub fn add(&mut self, item: Item) {
        self.items.insert(item.sku.clone(), item);
    }

    pub fn total(&self) -> u32 {
        self.items.values().map(|i| i.price).sum()
    }

    pub fn legacy_total(&self) -> u32 {
        let mut t = 0;
        for i in self.items.values() {
            t += i.price;
        }
        t
    }
}
