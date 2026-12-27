//! A simulated server for incident detection cameras (spec 045). It speaks OPC UA, as the server of FLIR Cascade does, but
//! nobody has published what is in that one: the names here are our own.
//!
//! Under the folder `Cameras` each camera has the variable `<camera>.Connected`, a Boolean, and one variable
//! per kind of incident, as `<camera>.StoppedVehicle`. That is an array of Int32 with the lanes in which the camera sees one,
//! empty for none. Lane 0 is a place beside the lanes.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use opcua::crypto::SecurityPolicy;
use opcua::server::address_space::Variable;
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::memory::{SimpleNodeManager, simple_node_manager};
use opcua::server::{ANONYMOUS_USER_TOKEN_ID, ServerBuilder, ServerHandle};
use opcua::types::{
    Array, DataValue, MessageSecurityMode, NodeId, ObjectId, StatusCode, Variant,
    VariantScalarTypeId,
};
use tokio::net::TcpListener;

/// The namespace of the cameras.
pub const NAMESPACE: &str = "urn:caudalis:simulated-camera-server";
/// The kinds of incident, as the variables are called.
pub const INCIDENTS: [&str; 8] = [
    "Collision",
    "StoppedVehicle",
    "WrongWayDriver",
    "Pedestrian",
    "FallenObject",
    "Fire",
    "Congestion",
    "SlowTraffic",
];
/// The server itself. OPC UA gives it a namespace of its own.
const APPLICATION: &str = "urn:caudalis:simulated-camera-server:application";
const CONNECTED: &str = "Connected";
/// More than a road of several hundred cameras needs.
const ITEMS: usize = 20_000;

/// Who may read the cameras.
#[derive(Clone, Debug)]
pub enum Security {
    /// Anybody, in clear text.
    None,
    /// Signed and encrypted, with Basic256Sha256. The server makes a key pair of its own in this directory. A client
    /// has to be in `trusted` there.
    Encrypted(PathBuf),
}

/// Why it does not run.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// Nobody can listen there.
    #[error("the camera server cannot listen: {0}")]
    Listen(#[from] io::Error),
    /// The library refuses the settings.
    #[error("the camera server cannot start: {0}")]
    Settings(String),
    /// There is no such camera or kind of incident.
    #[error("no such variable: {0}")]
    Unknown(StatusCode),
}

/// A server that runs. It stops when this is dropped.
pub struct CameraServer {
    handle: ServerHandle,
    nodes: Arc<SimpleNodeManager>,
    namespace: u16,
    address: SocketAddr,
}

impl Drop for CameraServer {
    fn drop(&mut self) {
        self.handle.cancel();
    }
}

impl CameraServer {
    /// Starts it, on the runtime of the caller. All cameras are connected and see nothing.
    pub async fn start(
        listen: SocketAddr,
        cameras: &[String],
        security: &Security,
    ) -> Result<Self, ServerError> {
        let listener = TcpListener::bind(listen).await?;
        let address = listener.local_addr()?;
        let users = [ANONYMOUS_USER_TOKEN_ID];
        let users: &[&str] = &users;
        let (policy, mode) = match security {
            Security::None => (SecurityPolicy::None, MessageSecurityMode::None),
            Security::Encrypted(_) => (
                SecurityPolicy::Basic256Sha256,
                MessageSecurityMode::SignAndEncrypt,
            ),
        };
        let metadata = NamespaceMetadata {
            namespace_uri: NAMESPACE.to_owned(),
            ..NamespaceMetadata::default()
        };
        let mut builder = ServerBuilder::new()
            .application_name("Simulated camera server")
            .application_uri(APPLICATION)
            .product_uri(APPLICATION)
            .host(address.ip().to_string())
            .port(address.port())
            .discovery_urls(vec![format!("opc.tcp://{address}/")])
            .trust_client_certs(false)
            .with_node_manager(simple_node_manager(metadata, "cameras"))
            .add_endpoint("cameras", ("/", policy, mode, users));
        builder
            .limits_mut()
            .subscriptions
            .max_monitored_items_per_sub = ITEMS;
        if let Security::Encrypted(directory) = security {
            builder = builder.create_sample_keypair(true).pki_dir(directory);
        }
        let (server, handle) = builder.build().map_err(ServerError::Settings)?;
        let settings = |what: &str| ServerError::Settings(what.to_owned());
        let nodes = handle.node_managers().get_of_type::<SimpleNodeManager>();
        let nodes = nodes.ok_or_else(|| settings("no address space"))?;
        let namespace = handle.get_namespace_index(NAMESPACE);
        let namespace = namespace.ok_or_else(|| settings("no namespace"))?;
        {
            let mut space = nodes.address_space().write();
            let folder = NodeId::new(namespace, "Cameras");
            let _ = space.add_folder(
                &folder,
                "Cameras",
                "Cameras",
                &ObjectId::ObjectsFolder.into(),
            );
            let mut variables = Vec::new();
            for camera in cameras {
                let name = format!("{camera}.{CONNECTED}");
                variables.push((name, Variant::from(true)));
                for incident in INCIDENTS {
                    variables.push((format!("{camera}.{incident}"), lanes_value(&[])));
                }
            }
            let variables = variables.into_iter().map(|(name, value)| {
                Variable::new(&NodeId::new(namespace, name.clone()), &name, &name, value)
            });
            let _ = space.add_variables(variables.collect(), &folder);
        }
        tokio::spawn(server.run_with(listener));
        Ok(Self {
            handle,
            nodes,
            namespace,
            address,
        })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// From now on this camera sees such an incident in these lanes, or no more of them if there are none.
    pub fn set_incident(
        &self,
        camera: &str,
        incident: &str,
        lanes: &[i32],
    ) -> Result<(), ServerError> {
        self.set(&format!("{camera}.{incident}"), lanes_value(lanes))
    }

    /// The server has a picture of this camera, or not any more.
    pub fn set_connected(&self, camera: &str, connected: bool) -> Result<(), ServerError> {
        self.set(&format!("{camera}.{CONNECTED}"), Variant::from(connected))
    }

    fn set(&self, name: &str, value: Variant) -> Result<(), ServerError> {
        let id = NodeId::new(self.namespace, name);
        let value = DataValue::new_now(value);
        let subscriptions = self.handle.subscriptions();
        let done = self.nodes.set_value(subscriptions, &id, None, value);
        done.map_err(ServerError::Unknown)
    }
}

fn lanes_value(lanes: &[i32]) -> Variant {
    let lanes: Vec<_> = lanes.iter().copied().map(Variant::from).collect();
    // All of them are of that type.
    Array::new(VariantScalarTypeId::Int32, lanes).map_or(Variant::Empty, Variant::from)
}
