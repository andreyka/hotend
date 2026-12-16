ARG BASE
FROM ${BASE}
COPY meter.py stub_api.py case.py /
ADD bundle.tar.gz /opt/hotend/
RUN chown -R 0:0 /opt/hotend && chmod -R a+rX /opt/hotend && chmod 644 /meter.py /stub_api.py /case.py
# A restrictive checkout umask may hide the base image's Python startup hook.
RUN chmod a+r /usr/local/lib/python3.12/site-packages/sitecustomize.py
WORKDIR /tmp
ENTRYPOINT ["python", "-IB", "/case.py"]
