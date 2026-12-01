import * as NodeDgram from "node:dgram";

import {
  DEFAULT_WAKE_ON_LAN_BROADCAST,
  DEFAULT_WAKE_ON_LAN_PORT,
  type MachineWakeOnLanConfig,
  parseMacAddress,
} from "@devbench/contracts";

/** Six 0xFF bytes, then the MAC sixteen times: what a sleeping NIC listens for. */
export function magicPacket(mac: ReadonlyArray<number>): Uint8Array {
  if (mac.length !== 6) throw new RangeError("A MAC address has six bytes.");
  const packet = new Uint8Array(6 + 16 * 6).fill(0xff, 0, 6);
  for (let repeat = 0; repeat < 16; repeat++) packet.set(mac, 6 + repeat * 6);
  return packet;
}

export interface MagicPacketTarget {
  readonly packet: Uint8Array;
  readonly address: string;
  readonly port: number;
}

export function magicPacketTarget(config: MachineWakeOnLanConfig): MagicPacketTarget {
  const mac = parseMacAddress(config.mac);
  if (mac === null) throw new RangeError("The Wake-on-LAN MAC address is not valid.");
  return {
    packet: magicPacket(mac),
    address: config.broadcast ?? DEFAULT_WAKE_ON_LAN_BROADCAST,
    port: config.port ?? DEFAULT_WAKE_ON_LAN_PORT,
  };
}

/** One UDP datagram with broadcast allowed, from an ephemeral port. */
export const sendUdpBroadcast = (target: MagicPacketTarget): Promise<void> =>
  new Promise<void>((resolve, reject) => {
    const socket = NodeDgram.createSocket("udp4");
    socket.once("error", (error) => {
      socket.close();
      reject(error);
    });
    socket.bind(0, () => {
      socket.setBroadcast(true);
      socket.send(target.packet, target.port, target.address, (error) => {
        socket.close();
        if (error) reject(error);
        else resolve();
      });
    });
  });
