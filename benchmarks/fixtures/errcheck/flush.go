package audit

import "io"

func flush(dest io.Writer) error {
	_, err := io.WriteString(dest, "\n")
	return err
}
