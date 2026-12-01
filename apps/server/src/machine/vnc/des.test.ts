import { describe, expect, it } from "@effect/vitest";

import { desEcbEncrypt, desEncryptBlock, vncAuthResponse } from "./des.ts";

const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString("hex");
const bytes = (text: string) => new Uint8Array(Buffer.from(text, "hex"));

describe("DES", () => {
  it("matches the published DES test vectors", () => {
    expect(hex(desEncryptBlock(bytes("133457799bbcdff1"), bytes("0123456789abcdef")))).toBe(
      "85e813540f0ab405",
    );
    expect(hex(desEncryptBlock(bytes("0e329232ea6d0d73"), bytes("8787878787878787")))).toBe(
      "0000000000000000",
    );
  });

  it("encrypts every block on its own (ECB), with or without OpenSSL's DES", () => {
    const key = bytes("133457799bbcdff1");
    const twice = desEcbEncrypt(key, bytes("0123456789abcdef0123456789abcdef"));
    expect(hex(twice)).toBe("85e813540f0ab40585e813540f0ab405");
  });
});

describe("vncAuthResponse", () => {
  it("encrypts the challenge with the bit-mirrored password as the key", () => {
    const challenge = Uint8Array.from({ length: 16 }, (_, index) => index);
    expect(hex(vncAuthResponse("password", challenge))).toBe("b866924125c8eebb9debc1db61c538e2");
  });

  it("pads a short password with zeros and uses only the first 8 characters", () => {
    const challenge = bytes("a1b2c3d4e5f60718293a4b5c6d7e8f90");
    expect(hex(vncAuthResponse("secret", challenge))).toBe("3b1e1b66111402f97e495d489df8fd48");
    expect(
      hex(
        vncAuthResponse(
          "password-and-more",
          Uint8Array.from({ length: 16 }, (_, i) => i),
        ),
      ),
    ).toBe("b866924125c8eebb9debc1db61c538e2");
  });
});
