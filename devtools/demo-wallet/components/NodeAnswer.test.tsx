// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { NodeAnswer } from "./NodeAnswer";

const refusal = { accepts: false, refusals: ["NONCE_TOO_HIGH"], text: "Refused: the nonce is ahead of the account's." };

describe("NodeAnswer", () => {
  afterEach(cleanup);

  it("says the answer matches the rules, and warns of nothing", () => {
    render(
      <NodeAnswer
        expectation={refusal}
        answer={{ kind: "refused", reason: "ahead", code: "NONCE_TOO_HIGH", expectedNonce: 3 }}
        fault="nonceAhead"
      />,
    );
    expect(screen.getByText("As expected")).toBeTruthy();
    expect(screen.queryByText(/answered otherwise than its rules/)).toBeNull();
  });

  it("warns when the node answers otherwise than the rules say, in every sheet that shows it", () => {
    render(<NodeAnswer expectation={refusal} answer={{ kind: "accepted", hash: "0x01", where: "pool" }} fault="nonceAhead" />);
    expect(screen.getByText("Not what the rules say")).toBeTruthy();
    expect(screen.getByText(/answered otherwise than its rules/)).toBeTruthy();
  });
});
