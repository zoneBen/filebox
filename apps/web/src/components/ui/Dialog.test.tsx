import { useState } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import { Dialog } from "./Dialog";

function DialogHarness({ tick }: { tick: number }) {
  const [value, setValue] = useState("");
  return (
    <Dialog open title={`Dialog ${tick}`} onClose={() => undefined}>
      <input
        aria-label="Name"
        value={value}
        onChange={(event) => setValue(event.target.value)}
      />
      <input aria-label="Other" />
    </Dialog>
  );
}

describe("Dialog", () => {
  it("focuses the first body field and keeps focus across rerenders", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<DialogHarness tick={0} />);
    const input = screen.getByLabelText("Name");
    expect(input).toHaveFocus();

    await user.type(input, "abc");
    expect(input).toHaveFocus();
    expect(input).toHaveValue("abc");

    rerender(<DialogHarness tick={1} />);
    expect(input).toHaveFocus();
    await user.type(input, "def");
    expect(input).toHaveValue("abcdef");
  });
});
