# A container image with one version of the node. It is updated by replacing the
# image. Made by packaging/build.py, which puts the two programs beside it.
FROM scratch

ARG VERSION
LABEL org.opencontainers.image.title="Crustline node" \
      org.opencontainers.image.source="https://github.com/crustline-org/crustline-core" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.version="${VERSION}"

COPY --chmod=755 crustd crustline-setup /usr/local/bin/
# Only for updates from ordinary file servers. Hubs prove their identity
# themselves.
COPY --chmod=644 ca-certificates.crt /
# A new volume takes over the owner of the directory.
COPY --chown=10001:10001 --chmod=700 home /crustline
# For temporary files of the databases.
COPY --chmod=1777 home /tmp

ENV PATH=/usr/local/bin \
    SSL_CERT_FILE=/ca-certificates.crt \
    CRUSTLINE_ROOT=/crustline \
    CRUSTLINE_PROGRAM=/usr/local/bin/crustd \
    CRUSTLINE_VERSION="${VERSION}"
USER 10001:10001
VOLUME /crustline
EXPOSE 7443/tcp 8443/tcp
STOPSIGNAL SIGTERM
ENTRYPOINT ["crustline-setup"]
CMD ["run"]
