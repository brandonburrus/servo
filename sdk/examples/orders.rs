//! A support agent for a shop. The customer is signed in, and the tools take who that is from
//! the session, so nothing that is written to the agent reaches the orders of another customer.
//!
//! `OPENAI_API_KEY=... cargo run -p servo-agent-sdk --example orders`

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{Agent, Call, Decision, Limits, Permission, Tool};

/// Who is signed in.
struct Customer {
    id: u32,
}

#[derive(Clone, Serialize)]
struct Order {
    id: String,
    #[serde(skip)]
    customer: u32,
    status: String,
}

/// Stands in for your database.
struct Shop {
    orders: Vec<Order>,
}

impl Shop {
    fn order(&self, id: &str, customer: u32) -> Option<Order> {
        let is_theirs = |order: &&Order| order.id == id && order.customer == customer;
        self.orders.iter().find(is_theirs).cloned()
    }
}

#[derive(Deserialize, JsonSchema)]
struct OrderId {
    /// The number of the order, such as `A-1001`.
    id: String,
}

fn support(shop: Arc<Shop>) -> Agent {
    let find = {
        let shop = Arc::clone(&shop);
        move |args: OrderId, call: Call| {
            let shop = Arc::clone(&shop);
            async move {
                let customer = call.context::<Customer>().ok_or("nobody is signed in")?;
                shop.order(&args.id, customer.id)
                    .ok_or("this customer has no such order")
            }
        }
    };
    let cancel = move |args: OrderId, call: Call| {
        let shop = Arc::clone(&shop);
        async move {
            let customer = call.context::<Customer>().ok_or("nobody is signed in")?;
            let order = shop
                .order(&args.id, customer.id)
                .ok_or("this customer has no such order")?;
            // Cancel it here.
            Ok::<_, &str>(format!("{} is canceled", order.id))
        }
    };
    Agent::new("support")
        .model("openai/gpt-6.2-sol")
        .instructions("You help the customers of a bike shop with their orders. Be brief.")
        .tool(Tool::new(
            "find-order",
            "Find one order of the customer.",
            find,
        ))
        .tool(Tool::new("cancel-order", "Cancel an order of the customer.", cancel).ask())
        .on_permission(|asked: Permission| async move {
            // Ask the customer here, on your page or in your chat.
            println!("Allowed: {}", asked.line);
            Decision::Allow
        })
        .limits(Limits::new().requests(20))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let shop = Shop {
        orders: vec![Order {
            id: "A-1001".to_owned(),
            customer: 7,
            status: "on its way".to_owned(),
        }],
    };
    let agent = support(Arc::new(shop));
    // Take the customer from your own sign-in.
    let session = agent.session().context(Customer { id: 7 }).await?;
    let result = session.run("Where is order A-1001?").await?;
    println!("{}", result.output);
    Ok(())
}
