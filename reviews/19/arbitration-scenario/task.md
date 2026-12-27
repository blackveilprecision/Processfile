# Write the letters with a program

`sh letter.sh data/<month>.csv` prints the content of `letters/<month>.txt`, so that nobody has to write it by hand any more.

1. One line for each customer, in the order of the data: `<customer>: <balance>`.
2. The balance is rounded to whole units, in the way of the letters so far.
3. The files in `data` and `letters` stay as they are.
4. A test covers it.
