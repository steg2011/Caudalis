//! Spec 042, AC8: a sign on the network goes to another field processor, over real buses.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_core::Alarm;
use caudalis_integration::Lab;
use caudalis_proto::api::{CommandSent, SetOverride};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, FieldProcessorId};

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[test]
fn inv_06_08_a_sign_on_the_network_goes_to_another_field_processor_and_back() {
    let mut lab = Lab::new();
    lab.share(|sign| sign.as_str().starts_with("speed"));
    lab.lead_etcd_from("a1");
    lab.start_nodes();
    lab.start_fields();
    lab.wait_until("a node is in control", seconds(20), || {
        lab.holder().is_some()
    });
    let (sign, wired) = (DeviceId::new("speed1"), DeviceId::new("lane1"));
    let home = lab.field_names().into_iter().map(FieldProcessorId::new);
    let home = home.into_iter().find(|f| lab.devices_of(f).contains(&sign));
    let home = home.unwrap();
    assert!(lab.devices_of(&home).contains(&wired));
    let holder = |device: &DeviceId| lab.driven_by(device).map(|(field, _)| field);
    // Nobody has it until a right that an earlier controller may have given has run out.
    lab.wait_until("the sign is at home", seconds(30), || {
        holder(&sign).as_ref() == Some(&home)
    });
    lab.wait_until_equal();
    lab.wait_until_connected();

    let set = |kmh: u32| {
        let value: OutputValue = Value::SpeedKmh(kmh).into();
        let body = SetOverride {
            value: Some(value.clone()),
        };
        let client = lab.client(lab.holder().unwrap()).unwrap();
        let sent = client.put::<CommandSent>("/v1/devices/speed1/override", &body);
        lab.runtime.block_on(sent).unwrap();
        lab.wait_until("the sign shows it", seconds(5), || {
            lab.output(&sign) == Some(value.clone())
        });
    };
    set(60);
    lab.stop_field(&home);
    lab.wait_until("another one drives the sign", seconds(25), || {
        holder(&sign).is_some_and(|field| field != home)
    });
    assert_eq!(lab.output(&sign), Some(Value::SpeedKmh(60).into()));
    assert_eq!(holder(&wired), None, "it is wired to the one that is off");
    let moved = |alarm: &Alarm| matches!(alarm, Alarm::DevicesMoved { devices, .. } if devices.contains(&sign));
    lab.wait_until("operators are told", seconds(5), || {
        lab.record.alarms().iter().any(|(_, alarm)| moved(alarm))
    });
    set(40);

    // An operator has something on it, so it stays when its own is back.
    lab.start_field(&home);
    lab.wait_until("the other one is back", seconds(10), || {
        holder(&wired).as_ref() == Some(&home)
    });
    std::thread::sleep(seconds(8));
    assert_ne!(holder(&sign).as_ref(), Some(&home));
    let client = lab.client(lab.holder().unwrap()).unwrap();
    let released = client.delete::<CommandSent>("/v1/devices/speed1/override");
    lab.runtime.block_on(released).unwrap();
    lab.wait_until("the sign is at home again", seconds(25), || {
        holder(&sign).as_ref() == Some(&home)
    });
    // Nothing on any bus was refused.
    assert_eq!(lab.refused_by_bus(), Vec::<String>::new());
}
