package failures

import (
	"errors"
	"fmt"
	"io"
	"os"
)

func Inspect(err error, reader io.Reader) error {
	if err == io.EOF {
		return fmt.Errorf("read failed: %v", err)
	}
	if _, ok := err.(*os.PathError); ok {
		return fmt.Errorf("double: %w, %w", err, io.EOF)
	}
	switch err {
	case nil:
		return nil
	case io.ErrUnexpectedEOF:
		return fmt.Errorf("early: %w", err)
	}
	if _, readErr := reader.Read(nil); readErr == io.EOF {
		return nil
	}
	if errors.New("eof") == io.EOF {
		return nil
	}
	return err
}
