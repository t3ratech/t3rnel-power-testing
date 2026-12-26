export function Notice({ message }: { message: string }) {
  return (
    <p role="status" className="notice">
      {message}
    </p>
  );
}
