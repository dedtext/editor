.. Sample reStructuredText for the lexer's tests and benchmark.
   It covers the markup that Sphinx projects and NumPy-style docstrings use.

=================
 Tidewater Guide
=================

:Author: The Tidewater maintainers
:Version: 2.3
:License: MIT

.. contents:: On this page
   :local:
   :depth: 2

Introduction
============

*Tidewater* computes **tide tables** from harmonic constituents. It reads
station files, fits ``amplitude`` and ``phase`` per constituent, and prints
predictions. See `the NOAA glossary <https://tidesandcurrents.noaa.gov>`_
or the Tides_ page, and read :pep:`8` before contributing.

.. _Tides: https://en.wikipedia.org/wiki/Tide

.. note::

   Predictions assume a stationary datum. Call :func:`tidewater.datum.shift`
   when the datum moves, and :class:`~tidewater.Station` for metadata.

Installing
----------

Install it from the package index::

    pip install tidewater

or from a checkout:

.. code-block:: console

   $ git clone https://example.org/tidewater.git
   $ cd tidewater && pip install -e .

Usage
-----

#. Load a station.
#. Fit its constituents.
#. Predict the water level.

- Station files may be gzipped.
- A constituent name is case-insensitive, so ``M2`` and ``m2`` match.

  * Nested items are set in under their parent.

.. code-block:: python
   :linenos:
   :emphasize-lines: 3

   from tidewater import Station, fit

   station = Station.load("seattle.json")
   model = fit(station, constituents=["M2", "S2", "K1", "O1"])
   for when, level in model.predict(hours=24):
       print(f"{when:%H:%M}  {level:+.2f} m")

The same in a session:

>>> from tidewater import Station
>>> Station.load("seattle.json").name
'Seattle'

Parameters
~~~~~~~~~~

station : Station
    The station whose record is fitted.
constituents : list of str, optional
    The constituents to fit. The default is the eight largest.

Returns
~~~~~~~

Model
    A fitted model, whose ``predict`` method yields pairs.

Constituents
------------

+-------------+-----------------+----------------------+
| Name        | Period (hours)  | Origin               |
+=============+=================+======================+
| ``M2``      | 12.42           | Principal lunar      |
|             |                 | semidiurnal          |
+-------------+-----------------+----------------------+
| ``S2``      | 12.00           | Principal solar      |
+-------------+-----------------+----------------------+
| ``K1``      | 23.93           | Lunisolar diurnal    |
+-------------+-----------------+----------------------+

=====  ========  =========
Name   Speed     Kind
=====  ========  =========
M2     28.98     lunar
S2     30.00     solar
=====  ========  =========

The level is a sum of cosines:

.. math::

   h(t) = H_0 + \sum_i A_i \cos(\omega_i t - \phi_i)

where :math:`\omega_i` is the speed of constituent *i*.

.. |tw| replace:: Tidewater

|tw| is maintained by volunteers [#]_.

.. [#] Contributions are welcome.

.. warning:: The tables are not for navigation.
