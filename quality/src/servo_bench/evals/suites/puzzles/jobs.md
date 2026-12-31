# Jobs

A workshop has 10 machines and 15 jobs. `data.json` has a list for each job: its steps in order, each as
`[machine, minutes]`. A step starts when the step before it is done and its machine is free, and it isn't interrupted.

`answer.json` is the order in which steps are started: a list of 150 job numbers, each from 0 to 14 and each ten times. The
first 3 in it is the first step of job 3, the second 3 its second step, and so on. Each step starts as early as it can after
the steps that stand before it in the list.

The last job has to be done after at most TARGET minutes. `python3 score.py` says how long yours takes.
