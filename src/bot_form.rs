use serde_json::{Value, json};

pub struct BotForm {
    pub id: String,
    pub custom_id: String,
    pub title: String,
    pub channel: String,
    pub application: String,
    pub message: String,
    pub fields: Vec<FormField>,
}

pub struct FormField {
    pub label: String,
    pub placeholder: String,
    pub value: String,
    pub multiline: bool,
    pub min: usize,
    pub max: usize,
    required: bool,
    custom_id: String,
    wrapper: u64,
    wrapper_id: Option<u64>,
    field_id: Option<u64>,
}

impl BotForm {
    pub fn from_event(event: &Value, channel: &str, application: &str, message: &str) -> Option<Self> {
        let id = event["id"].as_str().filter(|id| crate::model::sf(id) != 0)?;
        let custom_id = event["custom_id"].as_str().filter(|id| !id.is_empty() && id.chars().count() <= 100)?;
        let rows = event["components"].as_array().filter(|rows| (1..=5).contains(&rows.len()))?;
        let mut fields = Vec::with_capacity(rows.len());
        for row in rows {
            let wrapper = row["type"].as_u64()?;
            let field = match wrapper {
                1 => row["components"].as_array().filter(|fields| fields.len() == 1)?.first()?,
                18 => row.get("component")?,
                _ => return None,
            };
            if field["type"].as_u64() != Some(4) {
                return None;
            }
            let custom_id = field["custom_id"].as_str().filter(|id| !id.is_empty() && id.chars().count() <= 100)?;
            let max = field["max_length"].as_u64().unwrap_or(4_000).min(4_000) as usize;
            let min = field["min_length"].as_u64().unwrap_or(0).min(max as u64) as usize;
            fields.push(FormField {
                label: row["label"].as_str().or_else(|| field["label"].as_str()).unwrap_or("Text").to_owned(),
                placeholder: field["placeholder"].as_str().unwrap_or_default().to_owned(),
                value: field["value"].as_str().unwrap_or_default().to_owned(),
                multiline: field["style"].as_u64() == Some(2),
                required: field["required"].as_bool().unwrap_or(true),
                min, max,
                custom_id: custom_id.to_owned(),
                wrapper,
                wrapper_id: row["id"].as_u64(),
                field_id: field["id"].as_u64(),
            });
        }
        Some(Self {
            id: id.to_owned(),
            custom_id: custom_id.to_owned(),
            title: event["title"].as_str().unwrap_or("Bot form").to_owned(),
            channel: channel.to_owned(),
            application: application.to_owned(),
            message: message.to_owned(),
            fields,
        })
    }

    pub fn is_valid(&self) -> bool {
        self.fields.iter().all(|field| {
            let length = field.value.encode_utf16().count();
            (!field.required && length == 0)
                || (length >= field.min.max(usize::from(field.required)) && length <= field.max)
        })
    }

    pub fn response(&self) -> Value {
        let components: Vec<Value> = self.fields.iter().map(|field| {
            let mut input = json!({"type": 4, "custom_id": field.custom_id, "value": field.value});
            if let Some(id) = field.field_id { input["id"] = json!(id); }
            let mut row = if field.wrapper == 18 {
                json!({"type": 18, "component": input})
            } else {
                json!({"type": 1, "components": [input]})
            };
            if let Some(id) = field.wrapper_id { row["id"] = json!(id); }
            row
        }).collect();
        json!({"id": self.id, "custom_id": self.custom_id, "components": components})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_form_structure_and_checks_required_inputs() {
        let data = json!({
            "id":"100", "custom_id":"questionnaire",
            "components":[
                {"type":1, "components":[{"type":4, "label":"Name", "custom_id":"name","min_length":2}]},
                {"type":18,"id":5,"label":"Feedback","component":{"type":4,"id":8,"custom_id":"notes","required":false}}
            ]
        });
        let mut form = BotForm::from_event(&data, "200", "300", "400").unwrap();
        assert!(!form.is_valid());
        form.fields[0].value = "Mimi".into();
        assert!(form.is_valid());
        assert_eq!(form.response()["components"][0]["components"][0]["value"], "Mimi");
        assert_eq!(form.response()["components"][1]["component"]["id"], 8);
        let mut unsupported = data;
        unsupported["components"][1]["component"]["type"] = json!(19);
        assert!(BotForm::from_event(&unsupported, "200", "300", "400").is_none());
    }
}
