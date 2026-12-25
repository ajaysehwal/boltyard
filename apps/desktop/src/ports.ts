const portNames: Partial<Record<number, string>> = {
  9735: "Peer address",
  10009: "gRPC",
  8080: "REST",
  8443: "Lightning Terminal (HTTPS)",
  8444: "Lightning Terminal (HTTP)",
  3010: "REST",
  9736: "gRPC",
  3536: "gRPC",
  18443: "RPC",
  28334: "ZMQ blocks",
  28335: "ZMQ transactions",
};

/** What a port inside a container is for. */
export const portName = (port: number) => portNames[port] ?? `Port ${port}`;
