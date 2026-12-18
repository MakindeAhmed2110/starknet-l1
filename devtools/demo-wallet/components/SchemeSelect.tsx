/** A choice among the signature schemes the network accepts, for a key the wallet makes. */
export function SchemeSelect(props: {
  id: string;
  label: string;
  schemes: string[];
  value: string;
  onChange: (scheme: string) => void;
}) {
  return (
    <div className="field">
      <label htmlFor={props.id}>{props.label}</label>
      <select id={props.id} value={props.value} onChange={(event) => props.onChange(event.target.value)}>
        {props.schemes.map((scheme) => (
          <option key={scheme} value={scheme}>
            {scheme}
          </option>
        ))}
      </select>
    </div>
  );
}
