package check

import (
    "context"
    "os"
)

func Example(ctx context.Context) {
    os.Remove("one")
    _ = os.Remove("blank")
    os.Remove("intentional") //nolint:errcheck
    _ = context.WithValue(ctx, "id", "foo")
}
