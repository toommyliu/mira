use super::{
    ProtocolBackend, Result, field,
    inventory::{find, matches},
    list, object, optional,
    quests::held,
};
use crate::bridge::{BridgeError, GameAction, ShopsBackend, Value};
use crate::domain::player::MAX_RANK_POINTS;
use mira_protocol::{
    ItemId, ShopId, ShopItemId, World,
    world::{Item, Listing, Shop},
};

fn listing<'a>(shop: &'a Shop, selector: &Value) -> Option<&'a Listing> {
    let Value::Object(fields) = selector else {
        return None;
    };
    shop.items.iter().find(|l| match fields.get("shopItemId") {
        Some(id) => *id == Value::Number(l.id.0 as f64),
        None => matches(&l.item, selector),
    })
}

fn row(l: &Listing) -> Value {
    let item = &l.item;
    let faction = l.faction.map(|id| {
        object([
            field("id", id.0),
            field("name", l.faction_name.clone()),
            field("rep", l.required_rep),
        ])
    });
    let requirements = list(l.turn_in.iter().map(|need| {
        object([
            field("itemId", need.id.0),
            field("name", need.name.clone()),
            field("quantity", need.qty),
        ])
    }));
    object([
        field("shopItemId", l.id.0),
        field("itemId", item.id.0),
        field("name", item.name.clone()),
        field("description", item.description.clone()),
        field("category", item.kind.clone()),
        field("slot", item.slot.clone()),
        field("patternId", optional(l.pattern)),
        field("procId", optional(l.proc_id)),
        field("quantity", item.qty),
        field("maxStack", item.max_stack),
        field("cost", item.cost as f64),
        field("coins", item.coins),
        field("member", item.member),
        field("level", item.level),
        field("faction", optional(faction)),
        field("requirements", requirements),
    ])
}

fn budget(w: &World, coins: bool) -> u64 {
    if coins { w.coins } else { w.gold }
}

// Avatar.getItemByID also searches temporary items and the loaded bank.
// Shop tokens use invTree instead, which excludes the bank.
fn avatar_item(w: &World, id: ItemId) -> Option<&Item> {
    w.inventory
        .items
        .iter()
        .chain(&w.inventory.temp)
        .chain(&w.inventory.bank)
        .find(|i| i.id == id)
}

pub(super) struct BuyLimit {
    pub item: ItemId,
    pub is_class: bool,
    pub stack: u64,
    pub cost: u64,
    pub coins: bool,
    pub bundle: u32,
    pub token: Option<(ItemId, u32)>,
}

impl BuyLimit {
    pub fn units(self, w: &World, turn_in: impl Iterator<Item = Option<(ItemId, u32)>>) -> u32 {
        if self.is_class {
            return 1;
        }
        let owned = avatar_item(w, self.item).map_or(0, |i| u64::from(i.qty));
        let space = self.stack.saturating_sub(owned);
        let funds = budget(w, self.coins)
            .checked_div(self.cost)
            .unwrap_or(space);
        let mut units = space.min(funds).min(100_000) as u32;
        for material in turn_in {
            let Some((id, qty)) = material else { return 0 };
            let have = avatar_item(w, id).map_or(0, |i| i.qty);
            let bundles = have.checked_div(qty).unwrap_or(0);
            units = units.min(bundles.saturating_mul(self.bundle));
        }
        if let Some((id, qty)) = self.token {
            let have = held(w, id).map_or(0, |i| i.qty);
            units = units.min((have / qty).saturating_mul(self.bundle));
        }
        units
    }
}

fn maximum(w: &World, l: &Listing) -> u32 {
    let i = &l.item;
    BuyLimit {
        item: i.id,
        is_class: i.slot == "ar",
        stack: i.max_stack.into(),
        cost: i.cost,
        coins: i.coins,
        bundle: i.qty.max(1),
        token: l.token.as_ref().map(|t| (t.id, t.qty)),
    }
    .units(w, l.turn_in.iter().map(|m| Some((m.id, m.qty))))
}

fn class_unlocked(w: &World, l: &Listing) -> bool {
    let enough = |id, points| {
        w.inventory
            .item(ItemId(id))
            .is_some_and(|i| i.qty >= points)
    };
    let pair = match l.item.id.0 {
        319 | 2083 => {
            return [[16, 15654, 407], [20, 15651, 409]]
                .iter()
                .all(|group| group.iter().any(|&id| enough(id, MAX_RANK_POINTS)));
        }
        409 => [20, 15651],
        408 => [17, 15653],
        410 => [18, 15652],
        407 => [16, 15654],
        _ => return l.class.is_none_or(|id| enough(id.0, l.required_cp)),
    };
    pair.iter().any(|&id| enough(id, l.required_cp))
}

fn eligible(w: &World, shop: &Shop, l: &Listing) -> bool {
    let i = &l.item;
    (!l.staff || w.access_level >= 40)
        && (shop.field.is_empty() || w.progress.achievement(&shop.field, shop.index as u32))
        && (!i.member || w.member_days >= 0)
        && l.faction.is_none_or(|id| {
            w.inventory
                .factions
                .iter()
                .any(|f| f.id == id && f.rep >= l.required_rep)
        })
        && class_unlocked(w, l)
        && (i.quest_slot < 0
            || w.progress.value(i.quest_slot as u32).unwrap_or(0) >= i.quest_value.max(0) as u32)
        && !w
            .inventory
            .items
            .iter()
            .chain(&w.inventory.bank)
            .any(|held| held.id == i.id && held.qty >= held.max_stack)
        && budget(w, i.coins) >= i.cost
}

fn purchase(w: &World, selector: &Value, qty: i32) -> Option<(ShopItemId, u32)> {
    let shop = w.shop.as_ref()?;
    let l = listing(shop, selector)?;
    let qty = u32::try_from(qty).ok()?;
    let units = l.purchase(shop.id).units(qty).ok()?;
    // maximumShopBuys always returns one for classes, even without the required token.
    if l.item.slot == "ar"
        && let Some(token) = &l.token
        && held(w, token.id).is_none_or(|i| i.qty < token.qty)
    {
        return None;
    }
    ((!shop.limited || l.remaining < 0 || l.remaining as u32 >= units)
        && maximum(w, l) >= units
        && eligible(w, shop, l)
        && w.inventory.has_space_for_purchase(l, units))
    .then_some((l.id, units))
}

fn enhance(w: &World, selector: &Value) -> Option<(ItemId, ShopId)> {
    let shop = w.shop.as_ref()?;
    let l = listing(shop, selector)?;
    (l.item.kind.eq_ignore_ascii_case("enhancement")
        && l.item.level <= w.me()?.level
        && eligible(w, shop, l))
    .then_some((l.item.id, shop.id))
}

fn sale(i: &Item, quantity: i32) -> Option<u32> {
    let qty = if quantity == -1 {
        i.qty
    } else {
        u32::try_from(quantity).ok()?
    };
    let placed = matches!(i.kind.as_str(), "Floor Item" | "Wall Item");
    let bought = i.purchase_hours.is_some() || i.purchased_at_ms.is_some();
    (qty > 0
        && qty <= i.qty
        && (!i.equipped || placed && i.qty > 1)
        && (!i.coins || bought || i.cost == 0)
        && !i.meta.contains("NoSell")
        && i.char_item_id.is_some_and(|id| id.0 > 0))
    .then_some(qty)
}

impl ShopsBackend for ProtocolBackend<'_> {
    fn get_shop(&self) -> Result<Value> {
        Ok(self.read(|w| {
            optional(w.shop.as_ref().map(|s| {
                object([
                    field("id", s.id.0),
                    field("name", s.name.clone()),
                    field("merge", s.merge),
                    field("limited", s.limited),
                    field("house", s.house),
                    field("items", list(s.items.iter().map(row))),
                ])
            }))
        }))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| optional(w.shop.as_ref().and_then(|s| listing(s, &selector)).map(row))))
    }

    fn get_max_buy_quantity(&self, selector: Value) -> Result<i32> {
        Ok(self.read(|w| {
            w.shop
                .as_ref()
                .and_then(|s| listing(s, &selector))
                .map_or(0, |l| maximum(w, l) as i32)
        }))
    }

    fn is_open(&self, id: i32) -> Result<bool> {
        Ok(self.read(|w| {
            w.shop
                .as_ref()
                .is_some_and(|s| id <= 0 || s.id.0 == i64::from(id))
        }))
    }

    fn close(&self, id: i32) -> Result<bool> {
        self.connection()?
            .handle
            .close_shop(ShopId(id.into()))
            .map_err(|e| self.error(e))
    }

    fn load(&self, id: i32) -> Result<()> {
        self.send_action(GameAction::LoadShop, async move |h| {
            h.load_shop(ShopId(id.into())).await
        })?;
        Ok(())
    }

    fn load_hair_shop(&self, id: i32) -> Result<()> {
        self.send_action(GameAction::LoadHairShop, async move |h| {
            h.load_hair_shop(ShopId(id.into())).await
        })?;
        Ok(())
    }

    fn open_armor_customizer(&self) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn can_buy_item(&self, selector: Value, qty: i32) -> Result<bool> {
        Ok(self.read(|w| purchase(w, &selector, qty).is_some()))
    }

    fn buy(&self, selector: Value, qty: i32) -> Result<bool> {
        let now = self.session.now();
        let (listing, pending) =
            self.read(|w| (purchase(w, &selector, qty), w.purchase_pending(now)));
        let Some((id, units)) = listing else {
            return Ok(false);
        };
        if pending || self.connection()?.client.buying.get() {
            return Ok(false);
        }
        self.action(GameAction::BuyItem, || {
            self.send_once(
                |client| &client.buying,
                async move |h| h.buy_item(id, units).await,
            )
        })
    }

    fn can_enhance(&self, selector: Value) -> Result<bool> {
        Ok(self.read(|w| enhance(w, &selector).is_some()))
    }

    fn enhance(&self, selector: Value, item_id: i32) -> Result<bool> {
        let id = ItemId(item_id.into());
        let Some((enh, shop)) =
            self.read(|w| w.inventory.item(id).and_then(|_| enhance(w, &selector)))
        else {
            return Ok(false);
        };
        self.send_action(GameAction::BuyItem, async move |h| {
            h.enhance_item_shop(&[id], enh, shop).await
        })
    }

    fn sell(&self, selector: Value, qty: i32) -> Result<bool> {
        let Some((id, qty)) = self.read(|w| {
            let item = find(w, &selector)?;
            Some((item.id, sale(item, qty)?))
        }) else {
            return Ok(false);
        };
        self.send_action(GameAction::SellItem, async move |h| {
            h.sell_item(id, qty).await
        })
    }
}
