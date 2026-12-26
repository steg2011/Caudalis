use std::process::Command;

const LABEL: &str = "caudalis-lab";

/// A Docker network and the containers in it. All are removed when this is dropped.
pub struct Docker {
    name: String,
    /// This machine's address in the network.
    pub gateway: String,
}

fn docker(args: &[&str]) -> Result<String, String> {
    let output = Command::new("docker").args(args).output();
    let output = output.expect("docker is installed");
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(format!("docker {args:?}: {}", error.trim()))
    }
}

impl Docker {
    pub fn new() -> Self {
        let name = format!("caudalis-{:x}", caudalis_host::random() >> 32);
        let label = format!("{LABEL}={name}");
        docker(&["network", "create", "--label", &label, &name]).unwrap();
        let format = "{{(index .IPAM.Config 0).Gateway}}";
        let gateway = docker(&["network", "inspect", &name, "--format", format]).unwrap();
        Self { name, gateway }
    }

    /// Starts a container. `machine` names it within this installation.
    pub fn run(&self, machine: &str, image: &str, args: &[&str]) {
        self.run_with(machine, &[], image, args);
    }

    /// The same with more options for Docker.
    pub fn run_with(&self, machine: &str, options: &[&str], image: &str, args: &[&str]) {
        let container = self.container(machine);
        let label = format!("{LABEL}={}", self.name);
        let mut command = vec!["run", "--detach", "--name", &container, "--label", &label];
        command.extend(["--network", &self.name]);
        command.extend(options);
        command.push(image);
        command.extend(args);
        docker(&command).unwrap();
    }

    /// Its address, which can change when it is started again.
    pub fn address(&self, machine: &str) -> String {
        let format = "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}";
        let container = self.container(machine);
        docker(&["inspect", &container, "--format", format]).unwrap()
    }

    /// Stops it as a power failure would.
    pub fn kill(&self, machine: &str) {
        docker(&["kill", &self.container(machine)]).unwrap();
    }

    /// Starts it again with its disk as it was.
    pub fn start(&self, machine: &str) {
        docker(&["start", &self.container(machine)]).unwrap();
    }

    /// Everything that a container has printed.
    pub fn all_logs(&self, machine: &str) -> String {
        let output = Command::new("docker")
            .args(["logs", &self.container(machine)])
            .output();
        let output = output.unwrap();
        String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
    }

    /// Runs a program in a container as this user, and returns what it prints.
    pub fn exec(&self, machine: &str, user: &str, command: &[&str]) -> Result<String, String> {
        docker(&[&["exec", "--user", user, &self.container(machine)], command].concat())
    }

    /// The start of a shell script that runs here, in which this program runs in that container.
    pub fn in_container(&self, machine: &str, program: &str, options: &str) -> String {
        let container = self.container(machine);
        format!(
            "{program}() {{ docker exec --interactive {container} {program} {options} \"$@\"; }}\n"
        )
    }

    /// Has a program read its files again.
    pub fn hang_up(&self, machine: &str) {
        docker(&["kill", "--signal", "HUP", &self.container(machine)]).unwrap();
    }

    /// What Docker calls it.
    pub fn container(&self, machine: &str) -> String {
        format!("{}-{machine}", self.name)
    }

    /// The end of what a container printed.
    pub fn logs(&self, machine: &str) -> String {
        docker(&["logs", "--tail", "20", &self.container(machine)]).unwrap_or_default()
    }
}

impl Default for Docker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Docker {
    fn drop(&mut self) {
        let filter = format!("label={LABEL}={}", self.name);
        let ours = docker(&["ps", "--all", "--quiet", "--filter", &filter]).unwrap_or_default();
        let mut remove = vec!["rm", "--force", "--volumes"];
        remove.extend(ours.lines());
        let removed = docker(&remove).and_then(|_| docker(&["network", "rm", &self.name]));
        if let Err(error) = removed {
            eprintln!("{error}");
        }
    }
}
