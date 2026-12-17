ARG BASE
FROM ${BASE}
RUN --mount=type=bind,source=bundle.tar.gz,target=/bundle.tar.gz \
    mkdir /opt/hotend && tar --no-same-owner -xzf /bundle.tar.gz -C /opt/hotend && chmod -R a+rX /opt/hotend
COPY --chmod=644 meter.py stub_api.py case.py /
# A restrictive checkout umask may hide the base image's Python startup hook.
RUN chmod a+r /usr/local/lib/python3.12/site-packages/sitecustomize.py
WORKDIR /tmp
ENTRYPOINT ["python", "-IB", "/case.py"]
