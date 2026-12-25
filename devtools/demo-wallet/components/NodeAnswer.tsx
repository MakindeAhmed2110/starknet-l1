import { type Expectation, answerMatches } from "@/lib/faults";
import type { SentTransaction } from "@/lib/sentLog";

/**
 * What the node answered a transaction sent with checks off, beside what its rules, as the
 * wallet reads them, say it should: the fault, the expectation and the answer, and a warning
 * when they differ.
 */
export function NodeAnswer(props: { expectation: Expectation; answer: SentTransaction["answer"]; fault: string | undefined }) {
  const matches = answerMatches(props.expectation, props.answer);
  const said =
    props.answer.kind === "refused"
      ? (props.answer.code ?? "a refusal the wallet does not know")
      : props.answer.kind === "accepted"
        ? `accepted, in the ${props.answer.where === "included" ? "chain" : props.answer.where}`
        : "unconfirmed";
  return (
    <div className="node-answer">
      <div className="node-answer-head">
        <span className="label">Node&apos;s answer</span>
        <span className={`pill ${matches === true ? "now" : matches === false ? "bad" : "wait"}`}>
          {matches === true ? "As expected" : matches === false ? "Not what the rules say" : "Unknown"}
        </span>
      </div>
      <dl className="facts">
        <dt>Fault</dt>
        <dd>{props.fault ?? "none"}</dd>
        <dt>Expected</dt>
        <dd>{props.expectation.text}</dd>
        <dt>Answered</dt>
        <dd className="mono small">{said}</dd>
      </dl>
      {matches === false && (
        <p className="note warn">
          The node answered otherwise than its rules, as the wallet reads them, say. Worth a look: the bug may be in
          the node or in the wallet.
        </p>
      )}
    </div>
  );
}
