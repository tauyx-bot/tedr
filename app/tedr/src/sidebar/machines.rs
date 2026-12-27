use super::*;
impl Desk {
    pub(super) fn local(&self) -> bool {
        self.state
            .data
            .machines
            .first()
            .is_some_and(|m| Some(&m.id) == self.state.machine.as_ref())
    }
    pub(super) fn machine_name(&self) -> String {
        if self.local() {
            return "本机".into();
        }
        self.state
            .data
            .machines
            .iter()
            .find(|m| Some(&m.id) == self.state.machine.as_ref())
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "本机".into())
    }
}
