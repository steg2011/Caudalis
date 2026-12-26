# A field processor with systemd and polkit, to try the manager on. Its other services only wait.
FROM debian:trixie-slim
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends systemd dbus polkitd iproute2 >/dev/null \
  && rm -rf /var/lib/apt/lists/*
COPY waits.service /etc/systemd/system/caudalis-fp-agent.service
COPY waits.service /etc/systemd/system/caudalis-cabinet-nats.service
COPY waits.service /etc/systemd/system/secret.service
COPY waits.service /etc/systemd/system/caudalis-driver-rta.service
COPY waits.service /etc/systemd/system/caudalis-driver-ntcip.service
COPY waits.service /etc/systemd/system/caudalis-driver-sample.service
RUN for driver in rta ntcip sample; do mkdir /etc/systemd/system/caudalis-driver-$driver.service.d \
  && printf '[Unit]\nConditionPathExists=!/var/lib/caudalis-fp-manager/%s.off\n' $driver >/etc/systemd/system/caudalis-driver-$driver.service.d/off.conf; done \
  && systemctl enable -q caudalis-fp-agent caudalis-cabinet-nats caudalis-driver-rta caudalis-driver-ntcip caudalis-driver-sample secret
CMD ["/lib/systemd/systemd"]
