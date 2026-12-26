# syntax=docker/dockerfile:1
FROM ubuntu:24.04 AS base
ARG GIT_COMMIT
RUN apt-get update && apt-get install -y ccache
COPY --from=proj /mnt/elsewhere /x
RUN --mount=type=cache,target=/c git describe
