//! Foundation window. Identification pages arrive in M3.
use gpui::{prelude::*, *};
use xm_core::model::{Inventory, Value};
pub struct Summary {
    pub inventory: Inventory,
}
impl Render for Summary {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cpu = self
            .inventory
            .cpus
            .first()
            .map(|c| match &c.name {
                Value::Known { value, .. } => value.clone(),
                Value::Missing { missing } => missing.to_string(),
            })
            .unwrap_or_else(|| "CPU not supported yet".into());
        div()
            .size_full()
            .p_6()
            .bg(rgb(0x181c20))
            .text_color(rgb(0xe6e9ed))
            .flex()
            .flex_col()
            .gap_3()
            .font_family(blackbird::fonts::SANS)
            .child("xxmon · Foundation preview")
            .child(cpu)
            .child(
                self.inventory
                    .memory
                    .total
                    .get()
                    .map(|v| xm_core::units::Quantity::from(*v).format(false, true))
                    .unwrap_or_else(|| "Memory not supported yet".into()),
            )
            .child("Inventory and sensor pages are planned for M3.")
    }
}
