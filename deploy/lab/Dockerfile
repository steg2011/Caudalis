# All our programs in one image, for the lab only. `just lab-image` puts them in the context.
FROM debian:trixie-slim
COPY caudalis caudalis-node caudalis-fp-agent caudalis-sample-sign caudalis-probe /usr/bin/
RUN mkdir -p /var/lib/caudalis-node /var/lib/caudalis-fp-agent /run/caudalis-fp-agent /var/lib/caudalis-probe /signs
