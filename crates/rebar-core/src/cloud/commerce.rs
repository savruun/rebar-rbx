/*! game passes and developer products. the two APIs take the same
multipart fields and differ in their paths and in the names of a few JSON
keys. neither has a DELETE: the nearest call puts an item off sale. */

use super::{Client, CloudError, Multipart};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commerce {
    Pass,
    Product,
}

impl Commerce {
    pub fn name(self) -> &'static str {
        match self {
            Commerce::Pass => "pass",
            Commerce::Product => "product",
        }
    }

    fn base(self, universe: u64) -> String {
        match self {
            Commerce::Pass => format!("/game-passes/v1/universes/{universe}/game-passes"),
            Commerce::Product => {
                format!("/developer-products/v2/universes/{universe}/developer-products")
            }
        }
    }

    fn list_key(self) -> &'static str {
        match self {
            Commerce::Pass => "gamePasses",
            Commerce::Product => "developerProducts",
        }
    }

    fn id_key(self) -> &'static str {
        match self {
            Commerce::Pass => "gamePassId",
            Commerce::Product => "productId",
        }
    }

    fn icon_key(self) -> &'static str {
        match self {
            Commerce::Pass => "iconAssetId",
            Commerce::Product => "iconImageAssetId",
        }
    }
}

/// what rebar.toml sets for one pass or product.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    pub name: String,
    pub description: String,
    /// Robux. `None` puts the item off sale.
    pub price: Option<u64>,
    pub managed_pricing: bool,
}

/// one pass or product as Roblox has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub id: u64,
    pub fields: Fields,
    pub icon: Option<u64>,
}

/// an icon image to send with the item.
pub struct Icon<'a> {
    pub name: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

/// every pass or product of `universe`, through each page.
pub fn list(client: &Client, commerce: Commerce, universe: u64) -> Result<Vec<Remote>, CloudError> {
    let mut items = Vec::new();
    let mut token = String::new();
    loop {
        let mut path = format!("{}/creator?pageSize=50", commerce.base(universe));
        if !token.is_empty() {
            path.push_str(&format!("&pageToken={token}"));
        }
        let page = client.get(&path)?;
        for item in page
            .get(commerce.list_key())
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            items.push(remote(commerce, item)?);
        }
        match page.get("nextPageToken").and_then(Value::as_str) {
            Some(next) if !next.is_empty() => token = next.to_string(),
            _ => return Ok(items),
        }
    }
}

fn remote(commerce: Commerce, item: &Value) -> Result<Remote, CloudError> {
    let number = |value: Option<&Value>| match value {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    };
    let text = |key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let id = number(item.get(commerce.id_key())).ok_or_else(|| {
        CloudError::Response(format!("a {} without an ID: {item}", commerce.name()))
    })?;
    let for_sale = item
        .get("isForSale")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(Remote {
        id,
        fields: Fields {
            name: text("name"),
            description: text("description"),
            price: if for_sale {
                number(item.pointer("/priceInformation/defaultPriceInRobux"))
            } else {
                None
            },
            managed_pricing: item
                .get("isManagedPricingEnabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        icon: number(item.get(commerce.icon_key())).filter(|&icon| icon != 0),
    })
}

fn form(fields: &Fields, icon: Option<&Icon>) -> Multipart {
    let mut form = Multipart::new()
        .text("name", &fields.name)
        .text("description", &fields.description)
        .text(
            "isForSale",
            if fields.price.is_some() {
                "true"
            } else {
                "false"
            },
        )
        .text(
            "isManagedPricingEnabled",
            if fields.managed_pricing {
                "true"
            } else {
                "false"
            },
        );
    if let Some(price) = fields.price {
        form = form.text("price", &price.to_string());
    }
    if let Some(icon) = icon {
        form = form.file("imageFile", icon.name, icon.mime, icon.bytes);
    }
    form
}

/// creates a pass or product and returns its ID.
pub fn create(
    client: &Client,
    commerce: Commerce,
    universe: u64,
    fields: &Fields,
    icon: Option<&Icon>,
) -> Result<u64, CloudError> {
    let created = client.multipart("POST", &commerce.base(universe), &form(fields, icon))?;
    Ok(remote(commerce, &created)?.id)
}

/// sets every field of an existing pass or product with PATCH. the ID stays.
pub fn update(
    client: &Client,
    commerce: Commerce,
    universe: u64,
    id: u64,
    fields: &Fields,
    icon: Option<&Icon>,
) -> Result<(), CloudError> {
    let path = format!("{}/{id}", commerce.base(universe));
    client.multipart("PATCH", &path, &form(fields, icon))?;
    Ok(())
}

/** takes an item off sale with PATCH, the nearest thing to a delete that
Roblox offers. players who bought it keep it. */
pub fn take_off_sale(
    client: &Client,
    commerce: Commerce,
    universe: u64,
    id: u64,
) -> Result<(), CloudError> {
    let path = format!("{}/{id}", commerce.base(universe));
    client.multipart("PATCH", &path, &Multipart::new().text("isForSale", "false"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_listed_pass_reads_back() {
        let item = json!({
            "gamePassId": 111, "name": "VIP", "description": "perks", "isForSale": true,
            "iconAssetId": 9, "priceInformation": { "defaultPriceInRobux": 499 },
            "isManagedPricingEnabled": false
        });
        assert_eq!(
            remote(Commerce::Pass, &item).unwrap(),
            Remote {
                id: 111,
                fields: Fields {
                    name: "VIP".into(),
                    description: "perks".into(),
                    price: Some(499),
                    managed_pricing: false,
                },
                icon: Some(9),
            }
        );
    }

    #[test]
    fn an_item_off_sale_has_no_price() {
        let item = json!({ "productId": 5, "name": "Coins", "isForSale": false,
            "priceInformation": { "defaultPriceInRobux": 49 } });
        assert_eq!(remote(Commerce::Product, &item).unwrap().fields.price, None);
    }

    #[test]
    fn the_form_sends_price_only_on_sale() {
        let fields = Fields {
            name: "VIP".into(),
            description: String::new(),
            price: None,
            managed_pricing: false,
        };
        let body = String::from_utf8(form(&fields, None).body()).unwrap();
        assert!(body.contains("name=\"isForSale\"\r\n\r\nfalse"));
        assert!(!body.contains("name=\"price\""));
    }
}
