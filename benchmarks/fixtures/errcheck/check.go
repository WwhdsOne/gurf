package audit

import (
	"bytes"
	"fmt"
	"io"
	"strconv"

	"example.org/errcheck/queue"
)

func Audit(raw, amount any, dest io.Writer) {
	q := queue.New()
	defer q.Close()
	_, _ = q.Poll()
	err, _ := q.Poll()
	if err != nil {
		return
	}
	queue.New().Poll()

	label := raw.(string)
	number, _ := amount.(int)
	if _, ok := dest.(io.StringWriter); !ok {
		return
	}

	var buf bytes.Buffer
	fmt.Fprint(&buf, label)
	fmt.Fprint(dest, label)
	fmt.Println(number)
	_, _ = strconv.Atoi(label)
	_, _ = io.WriteString(dest, buf.String())
	defer flush(dest)
}
