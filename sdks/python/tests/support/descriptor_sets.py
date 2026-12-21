"""Descriptor sets a test builds, as `protoc --descriptor_set_out` writes them."""

from __future__ import annotations

from google.protobuf import descriptor_pb2


def file_of(name: str, package: str, *services: str) -> descriptor_pb2.FileDescriptorProto:
    file = descriptor_pb2.FileDescriptorProto(name=name, package=package, syntax="proto3")
    for service in services:
        file.service.add(name=service)
    return file


def descriptor_set(*files: descriptor_pb2.FileDescriptorProto) -> bytes:
    return descriptor_pb2.FileDescriptorSet(file=files).SerializeToString()
