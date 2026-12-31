use winadb_domain::{
    BridgeError, DeviceDescriptor, DeviceRecord, DeviceSerial, DeviceSnapshot, DeviceTarget,
    ErrorCode,
};

/// 一台设备在账本里的槽位。
///
/// `live` 为空表示本轮列表里已经看不到这台设备，但槽位仍留下，
/// 以便同一 serial 再出现时继续沿用并推进 generation。
#[derive(Clone, Debug)]
struct Slot {
    serial: DeviceSerial,
    generation: u64,
    live: Option<DeviceRecord>,
}

/// 用槽位向量保存当前设备和已消失设备的 generation。
///
/// 设备数量通常很少，线性查找足够；消失后的 generation 不能丢，
/// 否则重连后旧 `DeviceTarget` 可能再次命中。
#[derive(Debug, Default)]
pub struct DeviceRegistry {
    slots: Vec<Slot>,
    selected: Option<DeviceSerial>,
}

impl DeviceRegistry {
    pub fn reconcile(&mut self, devices: Vec<DeviceDescriptor>) -> DeviceSnapshot {
        let incoming = collapse_by_serial(devices);

        for slot in &mut self.slots {
            if slot.live.is_some() && !contains_serial(&incoming, &slot.serial) {
                // 消失本身就算一次连接寿命结束；即便随后立刻回来，也不能沿用旧 generation。
                slot.generation = slot.generation.saturating_add(1);
                slot.live = None;
            }
        }

        for descriptor in incoming {
            self.upsert(descriptor);
        }

        if self
            .selected
            .as_ref()
            .is_some_and(|serial| self.live_record(serial).is_none())
        {
            self.selected = None;
        }

        self.snapshot()
    }

    pub fn select(&mut self, serial: Option<DeviceSerial>) -> Result<DeviceSnapshot, BridgeError> {
        if let Some(serial) = &serial
            && self.live_record(serial).is_none()
        {
            return Err(BridgeError::new(
                ErrorCode::DeviceNotFound,
                "device.not_found",
                serial.redacted(),
            ));
        }
        self.selected = serial;
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> DeviceSnapshot {
        let mut devices: Vec<DeviceRecord> = self
            .slots
            .iter()
            .filter_map(|slot| slot.live.clone())
            .collect();
        devices.sort_by(|left, right| left.descriptor.serial.cmp(&right.descriptor.serial));
        DeviceSnapshot {
            devices,
            selected: self.selected.clone(),
        }
    }

    pub fn selected_record(&self) -> Option<&DeviceRecord> {
        self.selected
            .as_ref()
            .and_then(|serial| self.live_record(serial))
    }

    /// 仅当当前选中设备处于 online 时返回 target。
    #[must_use]
    pub fn current_online_target(&self) -> Option<DeviceTarget> {
        self.selected_record()
            .filter(|record| record.descriptor.state.is_online())
            .map(DeviceRecord::target)
    }

    /// 仅当 target 的 generation 仍对应当前在线连接时解析记录。
    #[must_use]
    pub fn current_online(&self, target: &DeviceTarget) -> Option<&DeviceRecord> {
        self.live_record(&target.serial).filter(|record| {
            record.generation == target.generation && record.descriptor.state.is_online()
        })
    }

    /// `serial` 是否已知且当前 online。
    ///
    /// 离线设备仍可被选中：用户可能在等它回来。只有后续概览加载才要求 online。
    #[must_use]
    pub fn is_online(&self, serial: &DeviceSerial) -> bool {
        self.live_record(serial)
            .is_some_and(|record| record.descriptor.state.is_online())
    }

    pub fn generation(&self, serial: &DeviceSerial) -> Option<u64> {
        self.live_record(serial).map(|record| record.generation)
    }

    fn upsert(&mut self, descriptor: DeviceDescriptor) {
        if let Some(index) = self.slot_index(&descriptor.serial) {
            let slot = &mut self.slots[index];
            let generation = match &slot.live {
                Some(previous) if same_link(&previous.descriptor, &descriptor) => slot.generation,
                // 仍在列表但 state/transport 变了，或刚从消失状态回来：都要换代。
                Some(_) | None => slot.generation.saturating_add(1),
            };
            slot.generation = generation;
            slot.live = Some(DeviceRecord {
                descriptor,
                generation,
            });
            return;
        }

        self.slots.push(Slot {
            serial: descriptor.serial.clone(),
            generation: 1,
            live: Some(DeviceRecord {
                descriptor,
                generation: 1,
            }),
        });
    }

    fn slot_index(&self, serial: &DeviceSerial) -> Option<usize> {
        self.slots.iter().position(|slot| &slot.serial == serial)
    }

    fn live_record(&self, serial: &DeviceSerial) -> Option<&DeviceRecord> {
        self.slots
            .iter()
            .find(|slot| &slot.serial == serial)
            .and_then(|slot| slot.live.as_ref())
    }
}

fn collapse_by_serial(devices: Vec<DeviceDescriptor>) -> Vec<DeviceDescriptor> {
    let mut collapsed = Vec::new();
    for descriptor in devices {
        if let Some(existing) = collapsed
            .iter_mut()
            .find(|item: &&mut DeviceDescriptor| item.serial == descriptor.serial)
        {
            *existing = descriptor;
        } else {
            collapsed.push(descriptor);
        }
    }
    collapsed
}

fn contains_serial(devices: &[DeviceDescriptor], serial: &DeviceSerial) -> bool {
    devices.iter().any(|device| &device.serial == serial)
}

fn same_link(previous: &DeviceDescriptor, current: &DeviceDescriptor) -> bool {
    previous.state == current.state
        && previous.platform == current.platform
        && previous.transport_id == current.transport_id
}

#[cfg(test)]
mod tests {
    use winadb_domain::{DevicePlatform, DeviceState};

    use super::*;

    fn serial(value: &str) -> DeviceSerial {
        DeviceSerial::new(value).expect("valid serial")
    }

    fn device(value: &str, state: DeviceState) -> DeviceDescriptor {
        device_with_transport(value, state, None)
    }

    fn device_with_transport(
        value: &str,
        state: DeviceState,
        transport_id: Option<u64>,
    ) -> DeviceDescriptor {
        DeviceDescriptor {
            serial: serial(value),
            state,
            platform: DevicePlatform::Android,
            product: None,
            model: None,
            device: None,
            transport_id,
        }
    }

    #[test]
    fn never_selects_first_device_implicitly() {
        let mut registry = DeviceRegistry::default();
        let snapshot = registry.reconcile(vec![
            device("one", DeviceState::Online),
            device("two", DeviceState::Online),
        ]);
        assert_eq!(snapshot.selected, None);
        assert_eq!(registry.current_online_target(), None);
        assert!(registry.selected_record().is_none());
    }

    #[test]
    fn selection_is_cleared_when_device_detaches() {
        let mut registry = DeviceRegistry::default();
        registry.reconcile(vec![device("one", DeviceState::Online)]);
        registry.select(Some(serial("one"))).expect("device exists");
        let snapshot = registry.reconcile(Vec::new());
        assert_eq!(snapshot.selected, None);
        assert_eq!(registry.current_online_target(), None);
    }

    #[test]
    fn an_offline_device_can_still_be_selected() {
        let mut registry = DeviceRegistry::default();
        registry.reconcile(vec![device("one", DeviceState::Offline)]);
        let one = serial("one");

        let snapshot = registry
            .select(Some(one.clone()))
            .expect("selection succeeds");
        assert_eq!(snapshot.selected.as_ref(), Some(&one));
        assert!(!registry.is_online(&one));
        assert_eq!(registry.current_online_target(), None);
    }

    #[test]
    fn is_online_tracks_the_current_state() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device("one", DeviceState::Online)]);
        assert!(registry.is_online(&one));

        registry.reconcile(vec![device("one", DeviceState::Unauthorized)]);
        assert!(!registry.is_online(&one));
        assert!(!registry.is_online(&serial("other")));
    }

    #[test]
    fn reconnect_bumps_generation() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device("one", DeviceState::Online)]);
        let first = registry.generation(&one).expect("generation");

        registry.reconcile(Vec::new());
        assert_eq!(registry.generation(&one), None);

        registry.reconcile(vec![device("one", DeviceState::Online)]);
        let reconnected = registry.generation(&one).expect("generation");
        assert!(reconnected > first);
    }

    #[test]
    fn generation_changes_after_state_transition_and_reconnect() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device("one", DeviceState::Online)]);
        let first = registry.generation(&one).expect("generation");
        registry.reconcile(vec![device("one", DeviceState::Offline)]);
        let second = registry.generation(&one).expect("generation");
        registry.reconcile(Vec::new());
        registry.reconcile(vec![device("one", DeviceState::Online)]);
        let third = registry.generation(&one).expect("generation");
        assert!(first < second && second < third);
    }

    #[test]
    fn transport_id_change_bumps_generation() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(11),
        )]);
        let first = registry.generation(&one).expect("generation");

        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(12),
        )]);
        let second = registry.generation(&one).expect("generation");
        assert_eq!(second, first + 1);
    }

    #[test]
    fn generation_is_stable_for_same_transport_and_metadata_changes() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        let mut first = device_with_transport("one", DeviceState::Online, Some(11));
        first.model = Some("old".to_owned());
        registry.reconcile(vec![first]);
        let generation = registry.generation(&one).expect("generation");

        let mut updated = device_with_transport("one", DeviceState::Online, Some(11));
        updated.model = Some("new".to_owned());
        registry.reconcile(vec![updated]);

        assert_eq!(registry.generation(&one), Some(generation));
        assert_eq!(
            registry
                .snapshot()
                .devices
                .first()
                .and_then(|record| record.descriptor.model.as_deref()),
            Some("new")
        );
    }

    #[test]
    fn transport_id_presence_changes_generation_conservatively() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(11),
        )]);
        let first = registry.generation(&one).expect("generation");

        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            None,
        )]);
        let missing = registry.generation(&one).expect("generation");

        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(12),
        )]);
        let replacement = registry.generation(&one).expect("generation");

        assert!(first < missing && missing < replacement);
    }

    #[test]
    fn selected_current_online_target_requires_online_state() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Offline,
            Some(1),
        )]);
        registry
            .select(Some(one.clone()))
            .expect("device exists even while offline");
        assert_eq!(registry.current_online_target(), None);

        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(1),
        )]);
        let target = registry.current_online_target().expect("online target");
        assert_eq!(target.serial, one);
        assert_eq!(
            registry.current_online(&target).map(DeviceRecord::target),
            Some(target)
        );
    }

    #[test]
    fn stale_target_is_rejected_after_reconnect() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(1),
        )]);
        registry.select(Some(one)).expect("device exists");
        let stale = registry.current_online_target().expect("online target");

        registry.reconcile(Vec::new());
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(1),
        )]);
        registry
            .select(Some(stale.serial.clone()))
            .expect("reconnected device can be selected again");

        assert_eq!(registry.current_online(&stale), None);
        assert_ne!(registry.current_online_target(), Some(stale));
    }

    #[test]
    fn stale_target_is_rejected_after_transport_id_change() {
        let mut registry = DeviceRegistry::default();
        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(1),
        )]);
        registry
            .select(Some(serial("one")))
            .expect("device exists and can be selected");
        let stale = registry.current_online_target().expect("online target");

        registry.reconcile(vec![device_with_transport(
            "one",
            DeviceState::Online,
            Some(2),
        )]);

        assert_eq!(registry.current_online(&stale), None);
        assert_ne!(registry.current_online_target(), Some(stale));
    }

    #[test]
    fn refuses_unknown_selection() {
        let mut registry = DeviceRegistry::default();
        let error = registry
            .select(Some(serial("missing")))
            .expect_err("must fail");
        assert_eq!(error.code, ErrorCode::DeviceNotFound);
        assert_eq!(error.message_key, "device.not_found");
    }

    #[test]
    fn later_duplicate_serial_wins_during_reconcile() {
        let mut registry = DeviceRegistry::default();
        let snapshot = registry.reconcile(vec![
            device_with_transport("one", DeviceState::Offline, Some(1)),
            device_with_transport("one", DeviceState::Online, Some(2)),
        ]);
        assert_eq!(snapshot.devices.len(), 1);
        assert_eq!(snapshot.devices[0].descriptor.state, DeviceState::Online);
        assert_eq!(snapshot.devices[0].descriptor.transport_id, Some(2));
    }
}
